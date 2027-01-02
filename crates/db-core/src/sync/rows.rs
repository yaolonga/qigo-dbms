use crate::{Cell, Column, Driver, Result, Table};
use serde::{Deserialize, Serialize};
use std::{
    collections::{hash_map::DefaultHasher, BTreeMap, HashSet},
    hash::{Hash, Hasher},
};

pub const ROW_LIMIT: usize = 10_000;
pub const KEYLESS_LIMIT: usize = 1_000;
pub const BATCH_SIZE: usize = 100;

type Row = Vec<Cell>;

#[derive(Deserialize, Debug, Clone)]
pub struct Rows {
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
}

#[derive(Serialize, Debug)]
pub struct RowDiff {
    pub columns: Vec<String>,
    pub keys: Vec<String>,
    pub inserts: usize,
    pub updates: usize,
    pub deletes: usize,
    pub samples: Vec<Sample>,
    /// A change detector for re-reading the same tables, never an authorization token.
    pub version: String,
    #[serde(skip)]
    changes: Vec<Change>,
}

#[derive(Serialize, Debug)]
pub struct Sample {
    pub kind: &'static str,
    pub before: Option<Row>,
    pub after: Option<Row>,
    pub sql: String,
    pub params: Row,
}

#[derive(Debug, PartialEq)]
enum Change {
    Insert(Row),
    Update(Row, Row),
    Delete(Row),
}

#[derive(Debug, Default)]
pub struct Write {
    pub sql: String,
    pub params: Row,
    pub count: usize,
}

fn key_order(cols: &[Column]) -> Result<Vec<String>> {
    let mut names = HashSet::new();
    if cols.is_empty() || cols.iter().any(|c| !names.insert(&c.name)) {
        return Err("没有可比对列或列名重复".into());
    }
    let mut keys = cols.iter().filter(|c| c.pk > 0).collect::<Vec<_>>();
    keys.sort_by_key(|c| c.pk);
    if keys.iter().enumerate().any(|(i, c)| c.pk != i + 1) {
        return Err("主键序号不完整".into());
    }
    Ok(keys.into_iter().map(|c| c.name.clone()).collect())
}

// A tuple of optional strings preserves NULL, empty strings, delimiter characters,
// and integers beyond the JavaScript safe range. Keyless rows form a multiset.
fn group(
    rows: Rows,
    names: &[String],
    keys: &[String],
    hash: &mut DefaultHasher,
) -> Result<BTreeMap<Row, Vec<Row>>> {
    let mut groups = BTreeMap::<Row, Vec<Row>>::new();
    let positions = names
        .iter()
        .map(|name| {
            rows.columns
                .iter()
                .position(|c| &c.name == name)
                .ok_or("两表可比对的列名不同，请先同步结构")
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let key_positions = keys
        .iter()
        .map(|k| names.iter().position(|n| n == k).unwrap())
        .collect::<Vec<_>>();
    for c in &rows.columns {
        (&c.name, &c.data_type, c.nullable, c.pk, c.read_only).hash(hash);
    }
    for mut row in rows.rows {
        if row.len() != names.len() {
            return Err("行与列数不一致".into());
        }
        let row: Row = positions.iter().map(|&i| row[i].take()).collect();
        let key = if keys.is_empty() {
            row.clone()
        } else {
            let key: Row = key_positions.iter().map(|&i| row[i].clone()).collect();
            if key.iter().any(Option::is_none) {
                return Err("主键含 NULL，无法安全匹配".into());
            }
            key
        };
        let bucket = groups.entry(key).or_default();
        if !keys.is_empty() && !bucket.is_empty() {
            return Err("主键值重复或文本表示有歧义，无法安全匹配".into());
        }
        bucket.push(row);
    }
    groups.hash(hash);
    Ok(groups)
}

pub fn compare_rows(
    driver: Driver,
    table: &Table,
    source: Rows,
    target: Rows,
    limit: usize,
) -> Result<RowDiff> {
    if table.view
        || !(1..=ROW_LIMIT).contains(&limit)
        || matches!(driver, Driver::Redis | Driver::Mongodb)
    {
        return Err("请选择普通表，行数上限为 1–10000".into());
    }
    let keys = key_order(&target.columns)?;
    if key_order(&source.columns)? != keys || source.columns.len() != target.columns.len() {
        return Err("两表主键、键顺序或列数不一致，请先同步结构".into());
    }
    let cap = if keys.is_empty() {
        limit.min(KEYLESS_LIMIT)
    } else {
        limit
    };
    if source.rows.len().max(target.rows.len()) > cap {
        return Err(format!(
            "{}超过 {cap} 行上限，已停止比对，不会按截断数据同步",
            if keys.is_empty() {
                "无主键表全量比对"
            } else {
                "表记录"
            }
        ));
    }
    let columns = target
        .columns
        .iter()
        .map(|c| c.name.clone())
        .collect::<Vec<_>>();
    let mut hash = DefaultHasher::new();
    (&table.schema, &table.name, limit).hash(&mut hash);
    let src = group(source, &columns, &keys, &mut hash)?;
    let mut dst = group(target, &columns, &keys, &mut hash)?;
    let mut out = RowDiff {
        columns,
        keys,
        inserts: 0,
        updates: 0,
        deletes: 0,
        samples: vec![],
        changes: vec![],
        version: format!("{:016x}", hash.finish()),
    };
    for (key, mut rows) in src {
        let old = dst.remove(&key).unwrap_or_default();
        if out.keys.is_empty() {
            let matched = rows.len().min(old.len());
            out.changes
                .extend(rows.into_iter().skip(matched).map(Change::Insert));
            out.changes
                .extend(old.into_iter().skip(matched).map(Change::Delete));
        } else {
            let row = rows.pop().unwrap();
            match old.into_iter().next() {
                Some(prev) if prev != row => out.changes.push(Change::Update(prev, row)),
                None => out.changes.push(Change::Insert(row)),
                _ => {}
            }
        }
    }
    out.changes
        .extend(dst.into_values().flatten().map(Change::Delete));
    out.changes.sort_by_key(|c| match c {
        Change::Insert(_) => 0,
        Change::Update(..) => 1,
        Change::Delete(_) => 2,
    });
    for change in &out.changes {
        let (kind, count, before, after) = match change {
            Change::Insert(row) => ("新增", &mut out.inserts, None, Some(row)),
            Change::Update(prev, row) => ("更新", &mut out.updates, Some(prev), Some(row)),
            Change::Delete(row) => ("删除", &mut out.deletes, Some(row), None),
        };
        *count += 1;
        if *count <= 5 {
            let write = if out.keys.is_empty() {
                Write::default()
            } else {
                out.statement(driver, table, std::slice::from_ref(change))?
            };
            fn sample(row: &Row) -> Row {
                row.iter()
                    .map(|v| {
                        v.as_ref().map(|s| {
                            if let Some((end, _)) = s.char_indices().nth(128) {
                                format!("{}…", &s[..end])
                            } else {
                                s.clone()
                            }
                        })
                    })
                    .collect()
            }
            out.samples.push(Sample {
                kind,
                before: before.map(sample),
                after: after.map(sample),
                sql: write.sql,
                params: sample(&write.params),
            });
        }
    }
    Ok(out)
}

impl RowDiff {
    /// A verification pass uses the same source and ordered primary keys.
    /// Retained extra rows must match in value, not just in number.
    pub fn matches_after(&self, actual: &Self, delete: bool) -> bool {
        let retained = if delete {
            &[][..]
        } else {
            &self.changes[self.inserts + self.updates..]
        };
        actual.keys == self.keys && actual.columns == self.columns && actual.changes == retained
    }

    fn statement(&self, driver: Driver, table: &Table, changes: &[Change]) -> Result<Write> {
        let dialect = driver.dialect();
        let target = dialect.qualified(table)?;
        let names = self
            .columns
            .iter()
            .map(|n| dialect.quote_identifier(n))
            .collect::<Result<Vec<_>>>()?;
        let mut params = vec![];
        let mut bind = |v: &Cell| {
            params.push(v.clone());
            if driver == Driver::Postgres {
                format!("${}", params.len())
            } else {
                "?".to_owned()
            }
        };
        let sql = match &changes[0] {
            Change::Insert(_) => {
                let mut values = vec![];
                for change in changes {
                    let Change::Insert(row) = change else {
                        return Err("插入批次无效".into());
                    };
                    values.push(format!(
                        "({})",
                        row.iter().map(&mut bind).collect::<Vec<_>>().join(", ")
                    ));
                }
                let identity = if driver == Driver::Postgres {
                    " OVERRIDING SYSTEM VALUE"
                } else {
                    ""
                };
                format!(
                    "INSERT INTO {target} ({}){identity} VALUES {}",
                    names.join(", "),
                    values.join(", ")
                )
            }
            change => {
                let (prefix, row) = if let Change::Update(before, after) = change {
                    let set = names
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| before[*i] != after[*i])
                        .map(|(i, name)| format!("{name} = {}", bind(&after[i])))
                        .collect::<Vec<_>>();
                    (format!("UPDATE {target} SET {}", set.join(", ")), before)
                } else if let Change::Delete(row) = change {
                    (format!("DELETE FROM {target}"), row)
                } else {
                    unreachable!()
                };
                let predicates = self
                    .keys
                    .iter()
                    .map(|key| {
                        let i = self.columns.iter().position(|n| n == key).unwrap();
                        format!("{} = {}", names[i], bind(&row[i]))
                    })
                    .collect::<Vec<_>>();
                format!("{prefix} WHERE {}", predicates.join(" AND "))
            }
        };
        Ok(Write {
            sql,
            params,
            count: changes.len(),
        })
    }

    /// Keep the number of bind parameters and transient allocations bounded.
    /// UPDATE and DELETE each expect one hit on the entire primary key.
    pub fn write_batches(
        &self,
        driver: Driver,
        table: &Table,
        delete: bool,
        mut emit: impl FnMut(Write) -> Result<()>,
    ) -> Result<()> {
        if self.keys.is_empty() {
            return Err("无主键表只支持全量比对，不允许写入".into());
        }
        let mut end = 0;
        while end < self.inserts {
            let start = end;
            let mut bytes = 0;
            while end < self.inserts
                && end - start < BATCH_SIZE
                && (end + 1 - start) * self.columns.len() <= 32000
                && bytes < 1024 * 1024
            {
                let Change::Insert(row) = &self.changes[end] else {
                    unreachable!()
                };
                bytes += row.iter().flatten().map(String::len).sum::<usize>();
                end += 1;
            }
            if end == start {
                return Err("一行绑定参数过多".into());
            }
            emit(self.statement(driver, table, &self.changes[start..end])?)?;
        }
        let count = self.inserts + self.updates + if delete { self.deletes } else { 0 };
        for change in &self.changes[end..count] {
            emit(self.statement(driver, table, std::slice::from_ref(change))?)?;
        }
        Ok(())
    }
}
