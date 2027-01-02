//! Compile a closed SELECT model. User input can only become a quoted name,
//! a bounded integer or a separately bound value, never an SQL expression.
use crate::{DatabaseKind, Dialect, Protocol, Result, Table, MAX_ROWS};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectPlan {
    from: Table,
    columns: Vec<Projection>,
    #[serde(default)]
    joins: Vec<Join>,
    #[serde(default)]
    groups: Vec<Group>,
    #[serde(default)]
    any: bool,
    #[serde(default)]
    order: Vec<Order>,
    limit: u32,
}
#[derive(Debug, Serialize)]
pub struct PreparedSelect {
    pub sql: String,
    pub params: Vec<String>,
}

#[derive(Debug, Deserialize, PartialEq)]
struct Field {
    table: usize,
    name: String,
}
#[derive(Debug, Deserialize)]
struct Projection {
    field: Field,
    aggregate: Option<Aggregate>,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
enum Aggregate {
    Count,
    Sum,
    Avg,
    Min,
    Max,
}
#[derive(Debug, Deserialize)]
struct Join {
    table: Table,
    left: bool,
    on: Vec<Equal>,
}
#[derive(Debug, Deserialize)]
struct Equal {
    source: Field,
    column: String,
}
#[derive(Debug, Deserialize)]
struct Group {
    any: bool,
    rules: Vec<Rule>,
}
#[derive(Debug, Deserialize)]
struct Rule {
    field: Field,
    op: Operator,
    value: Option<String>,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Operator {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Like,
    NotLike,
    IsNull,
    NotNull,
}
#[derive(Debug, Deserialize)]
struct Order {
    field: Field,
    desc: bool,
}

fn connector(any: bool) -> &'static str {
    if any {
        " OR "
    } else {
        " AND "
    }
}
fn field_sql(d: &dyn Dialect, f: &Field, available: usize) -> Result<String> {
    if f.table >= available {
        return Err("列引用了尚未加入的表".into());
    }
    Ok(format!("t{}.{}", f.table, d.quote_identifier(&f.name)?))
}
fn table_sql(d: &dyn Dialect, t: &Table) -> Result<String> {
    if d.protocol() == Protocol::Sqlite && t.schema.is_empty() {
        return Ok(format!(r#""main".{}"#, d.quote_identifier(&t.name)?));
    }
    d.qualified(t)
}
impl SelectPlan {
    pub fn compile(&self, kind: DatabaseKind) -> Result<PreparedSelect> {
        if self.limit == 0 || self.limit as usize > MAX_ROWS {
            return Err(format!("行数上限应为 1–{MAX_ROWS}"));
        }
        if self.columns.is_empty() || self.columns.len() > 2048 {
            return Err("请选择 1–2048 列".into());
        }
        if self.joins.len() > 16
            || self.order.len() > 64
            || self.groups.len() > 32
            || self.groups.iter().map(|g| g.rules.len()).sum::<usize>() > 256
        {
            return Err("查询超过 16 个连接、64 个排序、32 组或 256 个条件".into());
        }
        let d = kind.dialect();
        let pg = d.protocol() == Protocol::Postgres;
        let available = self.joins.len() + 1;
        let aggregated = self.columns.iter().any(|c| c.aggregate.is_some());
        let mut group_by = vec![];
        let mut projection = vec![];
        let mut expressions = vec![];
        for (i, c) in self.columns.iter().enumerate() {
            let field = field_sql(d, &c.field, available)?;
            let (expr, alias) = if let Some(agg) = &c.aggregate {
                let name = match agg {
                    Aggregate::Count => "COUNT",
                    Aggregate::Sum => "SUM",
                    Aggregate::Avg => "AVG",
                    Aggregate::Min => "MIN",
                    Aggregate::Max => "MAX",
                };
                (
                    format!("{name}({field})"),
                    Some(format!("{}_{}", name.to_ascii_lowercase(), i + 1)),
                )
            } else {
                if aggregated {
                    group_by.push(field.clone())
                }
                (field, None)
            };
            // PG extended protocol returns binary rows. Project text for the existing
            // lossless grid, retaining native expressions for grouping and sorting.
            projection.push(if pg {
                let name = d.quote_identifier(alias.as_deref().unwrap_or(&c.field.name))?;
                format!("CAST({expr} AS TEXT) AS {name}")
            } else if let Some(name) = alias {
                format!("{expr} AS {}", d.quote_identifier(&name)?)
            } else {
                expr.clone()
            });
            expressions.push(expr);
        }
        let mut sql = format!(
            "SELECT {}\nFROM {} t0",
            projection.join(", "),
            table_sql(d, &self.from)?
        );
        for (i, j) in self.joins.iter().enumerate() {
            if j.on.is_empty() || j.on.len() > 64 {
                return Err("每个连接需要 1–64 对列".into());
            }
            let target = i + 1;
            let kind = if j.left { "LEFT" } else { "INNER" };
            let table = table_sql(d, &j.table)?;
            let mut on = vec![];
            for pair in &j.on {
                let src = field_sql(d, &pair.source, target)?;
                let dst = d.quote_identifier(&pair.column)?;
                on.push(format!("{src} = t{target}.{dst}"));
            }
            sql.push_str(&format!(
                "\n{kind} JOIN {table} t{target} ON {}",
                on.join(" AND ")
            ));
        }
        let mut params = Vec::new();
        let mut groups = Vec::new();
        for group in &self.groups {
            if group.rules.is_empty() {
                return Err("条件组不能为空".into());
            }
            let mut rules = vec![];
            for r in &group.rules {
                let field = field_sql(d, &r.field, available)?;
                let op = match r.op {
                    Operator::Eq => "=",
                    Operator::Ne => "<>",
                    Operator::Lt => "<",
                    Operator::Le => "<=",
                    Operator::Gt => ">",
                    Operator::Ge => ">=",
                    Operator::Like => "LIKE",
                    Operator::NotLike => "NOT LIKE",
                    Operator::IsNull => "IS NULL",
                    Operator::NotNull => "IS NOT NULL",
                };
                if matches!(r.op, Operator::IsNull | Operator::NotNull) {
                    rules.push(format!("{field} {op}"));
                } else {
                    let value = r.value.as_ref().ok_or("请填写条件值")?;
                    if value.len() > 65536 || value.contains('\0') {
                        return Err("条件值不能含空字符或超过 64 KiB".into());
                    }
                    params.push(value.clone());
                    let marker = if pg {
                        format!("${}", params.len())
                    } else {
                        "?".into()
                    };
                    rules.push(format!("{field} {op} {marker}"));
                }
            }
            groups.push(format!("({})", rules.join(connector(group.any))));
        }
        if !groups.is_empty() {
            sql.push_str(&format!("\nWHERE {}", groups.join(connector(self.any))))
        }
        if !group_by.is_empty() {
            sql.push_str(&format!("\nGROUP BY {}", group_by.join(", ")))
        }
        let mut order = vec![];
        for entry in &self.order {
            let expr = if aggregated {
                let idx = self
                    .columns
                    .iter()
                    .position(|c| c.field == entry.field)
                    .ok_or("聚合查询只能按所选列排序")?;
                expressions[idx].clone()
            } else {
                field_sql(d, &entry.field, available)?
            };
            order.push(format!(
                "{expr} {}",
                if entry.desc { "DESC" } else { "ASC" }
            ));
        }
        if !order.is_empty() {
            sql.push_str(&format!("\nORDER BY {}", order.join(", ")))
        }
        sql.push('\n');
        sql.push_str(&d.pagination_clause(self.limit, 0));
        Ok(PreparedSelect { sql, params })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DatabaseKind::*;
    use serde_json::{json, Value};
    fn plan() -> Value {
        json!({"from":{"name":"销`售","schema":"","view":false},"columns":[{"field":{"table":0,"name":"列\"名"}}],"limit":25})
    }
    fn compile(v: Value, kind: DatabaseKind) -> Result<PreparedSelect> {
        serde_json::from_value::<SelectPlan>(v)
            .unwrap()
            .compile(kind)
    }
    #[test]
    fn delimited_identifiers_and_scopes() {
        let mut v = plan();
        assert_eq!(
            compile(v.clone(), Mysql).unwrap().sql,
            "SELECT t0.`列\"名`\nFROM `销``售` t0\nLIMIT 25 OFFSET 0"
        );
        assert!(compile(v.clone(), Sqlite).unwrap().sql.contains(
            r#"t0."列""名"
FROM "main"."销`售""#
        ));
        v["from"]["schema"] = json!("s\"1");
        assert!(compile(v, Postgres)
            .unwrap()
            .sql
            .contains(r#""s""1"."销`售" t0"#));
    }
    #[test]
    fn join_pairs_and_nulls_are_not_parameters() {
        let mut v = plan();
        v["joins"] = json!([{"table":{"schema":"a","name":"select","view":false},"left":true,"on":[{"source":{"table":0,"name":"b"},"column":"id"},{"source":{"table":0,"name":"a"},"column":"a"}]}]);
        v["groups"] =
            json!([{"any":true,"rules":[{"field":{"table":1,"name":"id"},"op":"isNull"}]}]);
        let q = compile(v, Postgres).unwrap();
        assert!(q.sql.contains(
            r#"LEFT JOIN "a"."select" t1 ON t0."b" = t1."id" AND t0."a" = t1."a"
WHERE (t1."id" IS NULL)"#
        ));
        assert!(q.params.is_empty());
    }
    #[test]
    fn values_stay_bound_in_group_order() {
        let mut v = plan();
        let val = "O'Brien\\' OR 1=1 -- ?";
        let f = json!({"table":0,"name":"id"});
        v["groups"] = json!([{"any":true,"rules":[{"field":f,"op":"like","value":val},{"field":f,"op":"ge","value":"1"}]},{"any":false,"rules":[{"field":f,"op":"ne","value":""},{"field":f,"op":"notNull"}]}]);
        for kind in [
            Mysql, OceanBase, TiDb, Sqlite, Postgres, KingbaseEs, GaussDb, OpenGauss, Dm,
        ] {
            let q = compile(v.clone(), kind).unwrap();
            assert_eq!(q.params, [val, "1", ""]);
            assert!(!q.sql.contains(val));
            assert!(q.sql.contains(") AND ("));
            if kind.dialect().protocol() == Protocol::Postgres {
                assert!(q
                    .sql
                    .contains(r#"LIKE $1 OR t0."id" >= $2) AND (t0."id" <> $3 AND"#));
            } else {
                assert_eq!(q.sql.matches('?').count(), 3)
            }
            if kind == Dm {
                assert!(q.sql.ends_with("OFFSET 0 ROWS FETCH NEXT 25 ROWS ONLY"))
            }
        }
    }
    #[test]
    fn aggregate_order_is_numeric_before_pg_grid_cast() {
        let mut v = plan();
        let f = json!({"table":0,"name":"amount"});
        v["columns"]
            .as_array_mut()
            .unwrap()
            .push(json!({"field":f,"aggregate":"SUM"}));
        v["order"] = json!([{"field":f,"desc":true}]);
        let q = compile(v, Postgres).unwrap();
        assert!(q
            .sql
            .contains(r#"CAST(SUM(t0."amount") AS TEXT) AS "sum_2""#));
        assert!(q.sql.contains(
            r#"GROUP BY t0."列""名"
ORDER BY SUM(t0."amount") DESC"#
        ));
    }
    #[test]
    fn reject_fragments_forward_references_and_invalid_bounds() {
        let mut v = plan();
        for name in ["x;DROP", "x--", "x.*", "", "a.b"] {
            v["columns"][0]["field"]["name"] = json!(name);
            assert!(compile(v.clone(), Sqlite).is_err());
        }
        let mut v = plan();
        v["joins"] = json!([{"table":v["from"],"left":false,"on":[{"source":{"table":1,"name":"x"},"column":"x"}]}]);
        assert!(compile(v, Sqlite).is_err());
        for n in [0, 1001] {
            let mut v = plan();
            v["limit"] = json!(n);
            assert!(compile(v, Mysql).is_err());
        }
        let mut v = plan();
        v["columns"][0]["aggregate"] = json!("COUNT(*) FROM t");
        assert!(serde_json::from_value::<SelectPlan>(v).is_err());
    }
}
