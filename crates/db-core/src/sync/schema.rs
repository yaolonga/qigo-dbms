use crate::{Column, Driver, Result, Table};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Native catalog text is only used for same-dialect, reviewable DDL. It never
/// participates in data synchronization or metadata queries.
#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct Object {
    pub definition: String,
    pub constraint: bool,
}
#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TableDef {
    pub table: Table,
    pub columns: Vec<Column>,
    #[serde(default)]
    pub defaults: BTreeMap<String, String>,
    #[serde(default)]
    pub special: BTreeMap<String, String>,
    #[serde(default)]
    pub primary_name: String,
    #[serde(default)]
    pub indexes: BTreeMap<String, Object>,
    #[serde(default)]
    pub foreign: BTreeMap<String, Object>,
    #[serde(default)]
    pub parents: Vec<String>,
    #[serde(default)]
    pub create: String,
    #[serde(default)]
    pub after: Vec<(i32, String)>,
    #[serde(default)]
    pub prevent_rebuild: bool,
}

type Steps = Vec<(i32, String)>;
#[derive(Serialize, Debug)]
pub struct Difference {
    pub kind: &'static str,
    pub object: &'static str,
    pub table: String,
    pub name: String,
    pub before: String,
    pub after: String,
    pub steps: Steps,
    pub warning: String,
    pub group: usize,
    #[serde(skip)]
    rebuild: bool,
    pub risky: bool,
}
#[derive(Serialize, Debug, Default)]
pub struct Comparison {
    pub differences: Vec<Difference>,
    pub notes: BTreeSet<String>,
}

/// Map only recognized type families. Never splice an unknown declaration
/// (or its unchecked width) into a different SQL dialect.
pub fn map_type(native: &str, to: Driver) -> String {
    use Driver::*;
    let upper = native.trim().to_ascii_uppercase();
    let base = upper.split(['(', ' ']).next().unwrap_or("");
    let args = upper
        .split_once('(')
        .and_then(|(_, s)| s.split_once(')'))
        .map(|(s, _)| s);
    let size = args.and_then(|s| s.parse::<u16>().ok()).filter(|n| *n > 0);
    let decimal = args.and_then(|s| {
        let (p, f) = s.split_once(',').unwrap_or((s, "0"));
        let (p, f) = (p.trim().parse::<u8>().ok()?, f.trim().parse::<u8>().ok()?);
        (p > 0 && p <= 65 && f <= 30 && f <= p).then(|| format!("DECIMAL({p},{f})"))
    });
    match (base, to) {
        ("BOOL" | "BOOLEAN", Sqlite) => "INTEGER",
        ("BOOL" | "BOOLEAN", _) => "BOOLEAN",
        ("BIGINT" | "INT8" | "BIGSERIAL", _) if upper.contains("UNSIGNED") => "DECIMAL(20,0)",
        ("BIGINT" | "INT8" | "BIGSERIAL", _) => "BIGINT",
        ("INT" | "INTEGER" | "INT4" | "SERIAL", _) if upper.contains("UNSIGNED") => "BIGINT",
        (
            "TINYINT" | "SMALLINT" | "MEDIUMINT" | "INT" | "INTEGER" | "INT2" | "INT4" | "SERIAL",
            _,
        ) => "INTEGER",
        ("VARCHAR" | "CHAR" | "CHARACTER", _) if size.is_some() => {
            return format!(
                "{}({})",
                if base == "CHAR" || upper.starts_with("CHARACTER(") {
                    "CHAR"
                } else {
                    "VARCHAR"
                },
                size.unwrap()
            )
        }
        ("DECIMAL" | "NUMERIC", _) => {
            return decimal.unwrap_or_else(|| {
                if to == Mysql {
                    "DECIMAL(65,30)".into()
                } else {
                    "NUMERIC".into()
                }
            })
        }
        ("REAL" | "DOUBLE" | "FLOAT" | "FLOAT8" | "FLOAT4", Postgres) => "DOUBLE PRECISION",
        ("REAL" | "DOUBLE" | "FLOAT" | "FLOAT8" | "FLOAT4", _) => "DOUBLE",
        ("DATE", _) => "DATE",
        ("TIME", _) => "TIME",
        ("TIMESTAMP" | "TIMESTAMPTZ" | "DATETIME", Mysql) => "DATETIME",
        ("TIMESTAMP" | "TIMESTAMPTZ" | "DATETIME", Sqlite) => "TEXT",
        ("TIMESTAMP" | "TIMESTAMPTZ" | "DATETIME", _) => "TIMESTAMP",
        ("BLOB" | "LONGBLOB" | "BYTEA" | "BINARY" | "VARBINARY", Postgres) => "BYTEA",
        ("BLOB" | "LONGBLOB" | "BYTEA" | "BINARY" | "VARBINARY", _) => "BLOB",
        _ => "TEXT",
    }
    .into()
}

fn names(d: Driver, cols: &[&Column]) -> Result<String> {
    Ok(cols
        .iter()
        .map(|c| d.dialect().quote_identifier(&c.name))
        .collect::<Result<Vec<_>>>()?
        .join(", "))
}
fn keys(def: &TableDef) -> Vec<&Column> {
    let mut cols = def.columns.iter().filter(|c| c.pk > 0).collect::<Vec<_>>();
    cols.sort_by_key(|c| c.pk);
    cols
}
fn describe(def: &TableDef, c: &Column) -> String {
    let mut s = format!(
        "{} {}",
        c.data_type,
        if c.nullable { "NULL" } else { "NOT NULL" }
    );
    if let Some(v) = def.defaults.get(&c.name) {
        s.push_str(&format!(" DEFAULT {v}"))
    }
    if let Some(v) = def.special.get(&c.name) {
        s.push_str(&format!(" {v}"))
    }
    if c.pk > 0 {
        s.push_str(&format!(" · 主键 #{}", c.pk))
    }
    s
}
fn column_sql(d: Driver, def: &TableDef, c: &Column, cross: bool) -> Result<String> {
    let name = d.dialect().quote_identifier(&c.name)?;
    let ty = if cross {
        map_type(&c.data_type, d)
    } else {
        c.data_type.clone()
    };
    let null = if c.nullable { "" } else { " NOT NULL" };
    let mut sql = format!("{name} {ty}{null}");
    if !cross {
        if let Some(v) = def.defaults.get(&c.name) {
            sql.push_str(&format!(" DEFAULT {v}"))
        }
        if let Some(v) = def.special.get(&c.name) {
            sql.push_str(&format!(" {v}"))
        }
    }
    Ok(sql)
}

fn create_table(d: Driver, src: &TableDef, table: &Table, cross: bool, rank: i32) -> Result<Steps> {
    let t = d.dialect().qualified(table)?;
    let mut steps = vec![];
    if !table.schema.is_empty() {
        steps.push((
            0,
            format!(
                "CREATE SCHEMA IF NOT EXISTS {}",
                d.dialect().quote_identifier(&table.schema)?
            ),
        ));
    }
    if !cross && !src.create.is_empty() {
        steps.push((100 + rank, src.create.clone()));
        for (stage, text) in &src.after {
            // Sequence adjustment in a full dump is a data operation.
            if !text.starts_with("SELECT setval(") {
                steps.push((10000 + stage, text.clone()))
            }
        }
    } else {
        let mut columns = src
            .columns
            .iter()
            .map(|c| column_sql(d, src, c, cross))
            .collect::<Result<Vec<_>>>()?;
        let pk = keys(src);
        if !pk.is_empty() {
            columns.push(format!("PRIMARY KEY ({})", names(d, &pk)?))
        }
        if !cross {
            for (key, obj) in &src.foreign {
                columns.push(format!(
                    "CONSTRAINT {} {}",
                    d.dialect().quote_identifier(key)?,
                    obj.definition
                ))
            }
            steps.extend(
                src.indexes
                    .values()
                    .filter(|obj| !obj.constraint)
                    .map(|obj| (10002, obj.definition.clone())),
            );
        }
        steps.push((
            100 + rank,
            format!("CREATE TABLE {t} (\n  {}\n)", columns.join(",\n  ")),
        ));
    }
    Ok(steps)
}

fn diff(
    table: &str,
    object: &'static str,
    name: &str,
    before: Option<String>,
    after: Option<String>,
) -> Difference {
    let kind = match (&before, &after) {
        (None, _) => "新增",
        (_, None) => "删除",
        _ => "变更",
    };
    Difference {
        kind,
        object,
        table: table.into(),
        name: name.into(),
        before: before.unwrap_or_default(),
        after: after.unwrap_or_default(),
        steps: vec![],
        warning: String::new(),
        group: 0,
        rebuild: false,
        risky: kind != "新增",
    }
}

fn compare_objects(
    d: Driver,
    t: &str,
    schema: &str,
    src: &BTreeMap<String, Object>,
    dst: &BTreeMap<String, Object>,
    fk: bool,
    cross: bool,
    out: &mut Vec<Difference>,
) -> Result<()> {
    for name in src.keys().chain(dst.keys()).collect::<BTreeSet<_>>() {
        let (a, b) = (src.get(name), dst.get(name));
        let label = |o: &Object| o.definition.clone();
        if a.map(label) == b.map(label) && a.map(|o| o.constraint) == b.map(|o| o.constraint) {
            continue;
        }
        let mut item = diff(
            t,
            if fk { "外键" } else { "索引" },
            name,
            b.map(label),
            a.map(label),
        );
        if cross {
            item.warning = "跨方言索引和外键需手动转换".into();
        } else if !fk
            && d == Driver::Mysql
            && a.is_some_and(|o| !o.definition.starts_with("CREATE "))
        {
            item.warning = "未能取得完整索引定义，请手工核对".into();
        } else if d == Driver::Sqlite
            && (fk || a.is_some_and(|o| o.constraint) || b.is_some_and(|o| o.constraint))
        {
            item.rebuild = true;
        } else {
            let key = d.dialect().quote_identifier(name)?;
            if let Some(old) = b {
                let sql = if fk && d == Driver::Mysql {
                    format!("ALTER TABLE {t} DROP FOREIGN KEY {key}")
                } else if fk || old.constraint {
                    format!("ALTER TABLE {t} DROP CONSTRAINT {key}")
                } else if d == Driver::Mysql {
                    format!("DROP INDEX {key} ON {t}")
                } else if schema.is_empty() {
                    format!("DROP INDEX {key}")
                } else {
                    format!("DROP INDEX {}.{key}", d.dialect().quote_identifier(schema)?)
                };
                item.steps.push((if fk { 1 } else { 2 }, sql));
            }
            if let Some(new) = a {
                let sql = if fk || new.constraint {
                    format!("ALTER TABLE {t} ADD CONSTRAINT {key} {}", new.definition)
                } else {
                    new.definition.clone()
                };
                item.steps.push((if fk { 10003 } else { 10002 }, sql));
            }
        }
        out.push(item);
    }
    Ok(())
}

fn compare_table(
    d: Driver,
    t: &str,
    src: &TableDef,
    dst: &TableDef,
    cross: bool,
    out: &mut Vec<Difference>,
) -> Result<()> {
    use Driver::*;
    let start = out.len();
    let left = src
        .columns
        .iter()
        .map(|c| (&c.name, c))
        .collect::<BTreeMap<_, _>>();
    let right = dst
        .columns
        .iter()
        .map(|c| (&c.name, c))
        .collect::<BTreeMap<_, _>>();
    for name in left
        .keys()
        .chain(right.keys())
        .copied()
        .collect::<BTreeSet<_>>()
    {
        let (a, b) = (left.get(name).copied(), right.get(name).copied());
        let before = b.map(|c| describe(dst, c));
        let after = a.map(|c| describe(src, c));
        if a.zip(b).is_some_and(|(new, old)| {
            new.data_type == old.data_type
                && new.nullable == old.nullable
                && new.pk == old.pk
                && src.defaults.get(name) == dst.defaults.get(name)
                && src.special.get(name) == dst.special.get(name)
        }) {
            continue;
        }
        let mut item = diff(t, "列", name, before, after);
        let col = d.dialect().quote_identifier(name)?;
        let prefix = format!("ALTER TABLE {t}");
        if cross && a.zip(b).is_some() {
            item.warning = "跨方言修改需核对类型和默认值".into();
        } else if a.is_none() {
            item.steps.push((5, format!("{prefix} DROP COLUMN {col}")));
        } else if d == Sqlite
            && (b.is_some()
                || a.is_some_and(|c| c.pk > 0)
                || src.special.contains_key(name)
                || src.defaults.get(name).is_some_and(|v| {
                    v.starts_with('(') || v.to_ascii_uppercase().starts_with("CURRENT_")
                }))
        {
            item.rebuild = true;
        } else if src
            .special
            .get(name)
            .is_some_and(|s| s.contains("GENERATED"))
            || dst
                .special
                .get(name)
                .is_some_and(|s| s.contains("GENERATED"))
        {
            item.warning = "请手工核对生成表达式或标识列".into();
        } else if let (Some(new), Some(old)) = (a, b) {
            if d == Mysql {
                item.steps.push((
                    5,
                    format!("{prefix} MODIFY COLUMN {}", column_sql(d, src, new, false)?),
                ));
            } else {
                let prefix = format!("{prefix} ALTER COLUMN {col}");
                let ty = new.data_type != old.data_type;
                if dst.defaults.contains_key(name) && (ty || !src.defaults.contains_key(name)) {
                    item.steps.push((5, format!("{prefix} DROP DEFAULT")));
                }
                if ty {
                    item.steps
                        .push((5, format!("{prefix} TYPE {}", new.data_type)))
                }
                if new.nullable != old.nullable {
                    item.steps.push((
                        5,
                        format!(
                            "{prefix} {} NOT NULL",
                            if new.nullable { "DROP" } else { "SET" }
                        ),
                    ));
                }
                if let Some(default) = src.defaults.get(name) {
                    if ty || dst.defaults.get(name) != Some(default) {
                        item.steps
                            .push((5, format!("{prefix} SET DEFAULT {default}")))
                    }
                }
                if item.steps.is_empty() {
                    continue;
                }
            }
        } else if let Some(new) = a {
            item.steps.push((
                5,
                format!("{prefix} ADD COLUMN {}", column_sql(d, src, new, cross)?),
            ));
            item.risky = cross || new.pk > 0 || (!new.nullable && !src.defaults.contains_key(name));
        }
        out.push(item);
    }
    let new = names(d, &keys(src))?;
    let old = names(d, &keys(dst))?;
    if new != old {
        let mut item = diff(
            t,
            "主键",
            "",
            (!old.is_empty()).then_some(old.clone()),
            (!new.is_empty()).then_some(new.clone()),
        );
        item.risky = true;
        if d == Sqlite {
            item.rebuild = true
        } else {
            if !old.is_empty() {
                let drop = if d == Mysql {
                    "PRIMARY KEY".into()
                } else {
                    format!(
                        "CONSTRAINT {}",
                        d.dialect().quote_identifier(&dst.primary_name)?
                    )
                };
                item.steps.push((3, format!("ALTER TABLE {t} DROP {drop}")));
            }
            if !new.is_empty() {
                item.steps
                    .push((6, format!("ALTER TABLE {t} ADD PRIMARY KEY ({new})")))
            }
        }
        out.push(item);
    }
    compare_objects(
        d,
        t,
        &dst.table.schema,
        &src.indexes,
        &dst.indexes,
        false,
        cross,
        out,
    )?;
    compare_objects(
        d,
        t,
        &dst.table.schema,
        &src.foreign,
        &dst.foreign,
        true,
        cross,
        out,
    )?;
    if d == Sqlite && out[start..].iter().any(|i| i.rebuild) {
        if cross {
            for item in out[start..].iter_mut().filter(|i| i.rebuild) {
                item.warning = "跨方言需要手工重建 SQLite 表".into();
            }
        } else {
            rebuild(t, src, dst, &mut out[start..], start)?;
        }
    }
    Ok(())
}

/// SQLite replaces the whole definition. Make every related difference one
/// indivisible opt-in, and keep the old rows in a transaction-local temp table.
fn rebuild(
    t: &str,
    src: &TableDef,
    dst: &TableDef,
    items: &mut [Difference],
    group: usize,
) -> Result<()> {
    let cols = src
        .columns
        .iter()
        .filter(|c| {
            !src.special.contains_key(&c.name) && dst.columns.iter().any(|old| old.name == c.name)
        })
        .collect::<Vec<_>>();
    let blocked =
        dst.prevent_rebuild || cols.is_empty() || !src.create.starts_with("CREATE TABLE ");
    for item in items.iter_mut() {
        item.rebuild = true;
        item.risky = true;
        item.steps.clear();
        item.warning = if blocked {
            "有外键引用、触发器、特殊表或无公共列，需手工重建"
        } else {
            "整表一起重建，仅保留同名普通列，目标独有列和索引会删除"
        }
        .into();
    }
    if !blocked {
        let list = names(Driver::Sqlite, &cols)?;
        let tmp = format!("temp.\"qigo_backup_{group}\"");
        let mut script = vec![
            "BEGIN IMMEDIATE".into(),
            format!("CREATE TABLE {tmp} AS SELECT {list} FROM main.{t}"),
            format!("DROP TABLE main.{t}"),
            src.create.clone(),
            format!("INSERT OR ABORT INTO main.{t} ({list}) SELECT {list} FROM {tmp}"),
            format!("DROP TABLE {tmp}"),
        ];
        script.extend(src.after.iter().map(|(_, sql)| sql.clone()));
        script.push("COMMIT".into());
        items[0].steps = script.into_iter().map(|sql| (9000, sql)).collect();
    }
    Ok(())
}

fn by_name(
    tables: Vec<TableDef>,
    driver: Driver,
    cross: bool,
) -> Result<BTreeMap<(String, String), TableDef>> {
    let mut map = BTreeMap::new();
    for def in tables {
        let mut schema = def.table.schema.clone();
        if cross && driver == Driver::Postgres && schema == "public" {
            schema.clear()
        }
        if def.table.view
            || def.columns.is_empty()
            || map.insert((schema, def.table.name.clone()), def).is_some()
        {
            return Err("目录不完整或有重复表，已停止对比".into());
        }
    }
    Ok(map)
}

// Order inline MySQL foreign keys after their parents, and drops in reverse.
fn ranks(tables: &BTreeMap<(String, String), TableDef>) -> BTreeMap<String, i32> {
    let mut order = BTreeMap::new();
    loop {
        let n = order.len();
        for def in tables.values() {
            if def
                .parents
                .iter()
                .all(|p| p == &def.table.name || order.contains_key(p))
            {
                let pos = order.len() as i32;
                order.entry(def.table.name.clone()).or_insert(pos);
            }
        }
        if n == order.len() {
            return order;
        }
    }
}

pub fn compare_schema(
    from: Driver,
    to: Driver,
    source: Vec<TableDef>,
    target: Vec<TableDef>,
) -> Result<Comparison> {
    if [from, to]
        .iter()
        .any(|d| matches!(d, Driver::Redis | Driver::Mongodb))
    {
        return Err("仅支持关系数据库".into());
    }
    if source.len().max(target.len()) > 2000 {
        return Err("单库对比最多 2000 张表".into());
    }
    let cross = from != to;
    let a = by_name(source, from, cross)?;
    let b = by_name(target, to, cross)?;
    let mut result = Comparison::default();
    if cross {
        result.notes.insert("仅匹配默认模式（PostgreSQL public）。建表草稿仅含普通列和主键，默认值、生成表达式、索引和外键需手工转换。未知类型映射为 TEXT，请核对精度、时区及自增。".into());
        for c in a.values().flat_map(|t| &t.columns) {
            result
                .notes
                .insert(format!("{} → {}", c.data_type, map_type(&c.data_type, to)));
        }
    }
    let (create, drop) = (ranks(&a), ranks(&b));
    for key in a.keys().chain(b.keys()).collect::<BTreeSet<_>>() {
        if cross && !key.0.is_empty() {
            result.notes.insert(format!("已跳过非默认模式 {}", key.0));
            continue;
        }
        let schema = if cross && to == Driver::Postgres {
            "public".into()
        } else {
            key.0.clone()
        };
        let table = Table {
            schema,
            name: key.1.clone(),
            view: false,
        };
        let t = to.dialect().qualified(&table)?;
        let out = &mut result.differences;
        let start = out.len();
        match (a.get(key), b.get(key)) {
            (Some(src), Some(dst)) => compare_table(to, &t, src, dst, cross, out)?,
            (Some(src), None) => {
                let mut item = diff(
                    &t,
                    "表",
                    "",
                    None,
                    Some(format!(
                        "{} 列 · {} 索引 · {} 外键",
                        src.columns.len(),
                        src.indexes.len(),
                        src.foreign.len()
                    )),
                );
                item.steps = create_table(
                    to,
                    src,
                    &table,
                    cross,
                    *create.get(&table.name).unwrap_or(&2000),
                )?;
                item.risky = cross;
                if !create.contains_key(&table.name) {
                    item.warning = "引用缺失或循环，请核对建表顺序".into();
                    item.risky = true
                }
                out.push(item)
            }
            (None, Some(dst)) => {
                let mut item = diff(
                    &t,
                    "表",
                    "",
                    Some(format!("{} 列", dst.columns.len())),
                    None,
                );
                item.steps.push((
                    20000 - drop.get(&table.name).copied().unwrap_or(0),
                    format!("DROP TABLE {t}"),
                ));
                out.push(item)
            }
            _ => unreachable!(),
        }
        for (index, item) in out.iter_mut().enumerate().skip(start) {
            item.group = if item.rebuild && !cross { start } else { index };
            if cross {
                item.risky = true
            }
        }
    }
    Ok(result)
}
