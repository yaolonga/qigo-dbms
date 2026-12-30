use super::*;
use mysql::{prelude::Queryable, Conn, OptsBuilder, SslOpts, TxOpts, Value};

pub struct Mysql(Conn);

impl Mysql {
    pub fn open(p: &Profile, password: Option<&str>, db: &str) -> Result<Self> {
        let options = OptsBuilder::new()
            .ip_or_hostname(Some(&p.host))
            .tcp_port(p.port)
            .user(Some(&p.user))
            .pass(password)
            .db_name((!db.is_empty()).then_some(db))
            .prefer_socket(false)
            .additional_capabilities(mysql::consts::CapabilityFlags::CLIENT_FOUND_ROWS)
            .tcp_connect_timeout(Some(std::time::Duration::from_secs(8)))
            .ssl_opts(p.tls.then(SslOpts::default));
        Conn::new(options).map(Self).map_err(error)
    }
}

impl Session for Mysql {
    fn databases(&mut self) -> Result<Vec<String>> {
        self.0.query("SHOW DATABASES").map_err(error)
    }

    fn tables(&mut self) -> Result<Vec<Table>> {
        self.0
            .query_map(
                "SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES
            WHERE TABLE_SCHEMA = DATABASE() ORDER BY TABLE_NAME",
                |(name, kind): (String, String)| Table {
                    schema: "".into(),
                    name,
                    view: kind == "VIEW",
                },
            )
            .map_err(error)
    }

    fn describe(&mut self, table: &Table) -> Result<Structure> {
        if !table.schema.is_empty() {
            return Err("请先切换数据库".into());
        }
        let columns = self.0.exec_map("SELECT c.COLUMN_NAME, c.COLUMN_TYPE, c.IS_NULLABLE, COALESCE(k.ORDINAL_POSITION, 0), c.EXTRA, c.DATA_TYPE
            FROM information_schema.COLUMNS c LEFT JOIN information_schema.KEY_COLUMN_USAGE k
            ON k.TABLE_SCHEMA=c.TABLE_SCHEMA AND k.TABLE_NAME=c.TABLE_NAME AND k.COLUMN_NAME=c.COLUMN_NAME AND k.CONSTRAINT_NAME='PRIMARY'
            WHERE c.TABLE_SCHEMA=DATABASE() AND c.TABLE_NAME=? ORDER BY c.ORDINAL_POSITION", (&table.name,),
            |(name, data_type, nullable, pk, extra, kind): (String, String, String, usize, String, String)| Column {
                name, data_type, pk, nullable: nullable=="YES",
                read_only: extra.contains(" GENERATED") || kind.contains("blob") || kind.contains("binary") || kind=="bit",
            }).map_err(error)?;
        let indexes = self.0.exec_map("SELECT INDEX_NAME, NON_UNIQUE, COALESCE(GROUP_CONCAT(COLUMN_NAME ORDER BY SEQ_IN_INDEX SEPARATOR ', '), '表达式')
            FROM information_schema.STATISTICS WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME=?
            GROUP BY INDEX_NAME, NON_UNIQUE ORDER BY INDEX_NAME", (&table.name,),
            |(name, non_unique, definition): (String,u64,String)| Index { name, unique: non_unique==0, definition }).map_err(error)?;
        Ok(Structure { columns, indexes })
    }

    fn query(&mut self, sql: &str) -> Result<Grid> {
        let mut result = self.0.query_iter(sql).map_err(error)?;
        let mut grid = Grid::default();
        while let Some(set) = result.iter() {
            grid = Grid::default();
            grid.columns = set
                .columns()
                .as_ref()
                .iter()
                .map(|c| c.name_str().into_owned())
                .collect();
            if grid.columns.is_empty() {
                grid.affected = Some(set.affected_rows());
            }
            for row in set {
                let row = row.map_err(error)?;
                if grid.rows.len() >= MAX_ROWS {
                    grid.truncated = true;
                    continue;
                }
                grid.rows.push(
                    row.unwrap()
                        .into_iter()
                        .map(|v| match v {
                            Value::NULL => None,
                            Value::Bytes(b) => {
                                Some(String::from_utf8(b).unwrap_or_else(|e| binary(e.as_bytes())))
                            }
                            v => Some(v.as_sql(false)),
                        })
                        .collect(),
                );
            }
        }
        Ok(grid)
    }

    fn update(&mut self, sql: &str, params: Vec<Cell>) -> Result<()> {
        let mut tx = self.0.start_transaction(TxOpts::default()).map_err(error)?;
        tx.exec_drop(sql, params).map_err(error)?;
        check_count(tx.affected_rows())?;
        tx.commit().map_err(error)
    }

    fn is_connection_error(&self, message: &str) -> bool {
        likely_connection_error(message)
    }
}
