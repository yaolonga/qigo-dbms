use super::*;
use fallible_iterator::FallibleIterator;
use rusqlite::{params_from_iter, types::ValueRef, Batch, Connection, OpenFlags};

pub struct Sqlite(Connection);

impl Sqlite {
    pub fn open(path: &str) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )
        .map_err(error)?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .map_err(error)?;
        Ok(Self(conn))
    }
}

impl Session for Sqlite {
    fn databases(&mut self) -> Result<Vec<String>> {
        self.0
            .query_row("SELECT count(*) FROM sqlite_schema", [], |_| {
                Ok(vec!["main".into()])
            })
            .map_err(error)
    }

    fn tables(&mut self) -> Result<Vec<Table>> {
        let mut stmt = self
            .0
            .prepare(
                "SELECT name, type='view' FROM sqlite_schema
            WHERE type IN ('table','view') AND name NOT GLOB 'sqlite_*' ORDER BY name",
            )
            .map_err(error)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(Table {
                    schema: "".into(),
                    name: row.get(0)?,
                    view: row.get(1)?,
                })
            })
            .map_err(error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(error)
    }

    fn describe(&mut self, table: &Table) -> Result<Structure> {
        if !table.schema.is_empty() {
            return Err("SQLite 仅支持 main".into());
        }
        let mut stmt = self.0.prepare(r#"SELECT name, type, "notnull", pk, hidden FROM pragma_table_xinfo(?) WHERE hidden != 1"#).map_err(error)?;
        let columns = stmt
            .query_map([&table.name], |row| {
                let data_type: String = row.get(1)?;
                let pk = row.get(3)?;
                Ok(Column {
                    name: row.get(0)?,
                    nullable: !row.get::<_, bool>(2)? && pk == 0,
                    read_only: row.get::<_, i32>(4)? != 0 || data_type.eq_ignore_ascii_case("BLOB"),
                    pk,
                    data_type,
                })
            })
            .map_err(error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(error)?;
        let mut stmt = self.0.prepare(r#"SELECT i.name, i."unique", coalesce(s.sql,
            (SELECT group_concat(name, ', ') FROM pragma_index_info(i.name)), '')
            FROM pragma_index_list(?) i LEFT JOIN sqlite_schema s ON s.name=i.name AND s.type='index'"#).map_err(error)?;
        let indexes = stmt
            .query_map([&table.name], |r| {
                Ok(Index {
                    name: r.get(0)?,
                    unique: r.get(1)?,
                    definition: r.get(2)?,
                })
            })
            .map_err(error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(error)?;
        Ok(Structure { columns, indexes })
    }

    fn query(&mut self, sql: &str) -> Result<Grid> {
        let mut batch = Batch::new(&self.0, sql);
        let mut stmt = batch.next().map_err(error)?.ok_or("请输入 SQL")?;
        if batch.next().map_err(error)?.is_some() {
            return Err("请选中一条 SQL 执行".into());
        }
        let mut grid = Grid::default();
        grid.columns = stmt.column_names().into_iter().map(String::from).collect();
        if grid.columns.is_empty() {
            grid.affected = Some(stmt.execute([]).map_err(error)? as u64);
            return Ok(grid);
        }
        let mut rows = stmt.query([]).map_err(error)?;
        while let Some(row) = rows.next().map_err(error)? {
            if grid.rows.len() >= MAX_ROWS {
                grid.truncated = true;
                break;
            }
            let mut values = Vec::new();
            for i in 0..grid.columns.len() {
                values.push(match row.get_ref(i).map_err(error)? {
                    ValueRef::Null => None,
                    ValueRef::Integer(v) => Some(v.to_string()),
                    ValueRef::Real(v) => Some(v.to_string()),
                    ValueRef::Text(v) => Some(String::from_utf8_lossy(v).into_owned()),
                    ValueRef::Blob(v) => Some(binary(v)),
                });
            }
            grid.rows.push(values);
        }
        Ok(grid)
    }

    fn update(&mut self, sql: &str, params: Vec<Cell>) -> Result<()> {
        let tx = self.0.transaction().map_err(error)?;
        let count = tx.execute(sql, params_from_iter(params)).map_err(error)?;
        check_count(count as u64)?;
        tx.commit().map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollback_if_location_is_not_unique() {
        let mut db = Sqlite(Connection::open_in_memory().unwrap());
        db.0.execute_batch("CREATE TABLE t(v); INSERT INTO t VALUES (1), (2)")
            .unwrap();
        assert!(db.update("UPDATE t SET v = ?", vec![None]).is_err());
        assert_eq!(
            db.query("SELECT sum(v) FROM t").unwrap().rows[0][0].as_deref(),
            Some("3")
        );
    }
}
