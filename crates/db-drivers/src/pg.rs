use super::*;
use bytes::BytesMut;
use futures_util::TryStreamExt;
use postgres_native_tls::MakeTlsConnector;
use tokio::runtime::{Builder, Runtime};
use tokio_postgres::{
    config::SslMode,
    types::{Format, IsNull, ToSql, Type},
    Client, Config, SimpleQueryMessage,
};

pub struct Pg {
    client: Client,
    runtime: Runtime,
}

fn pg_error(e: tokio_postgres::Error) -> String {
    e.as_db_error()
        .map(|err| err.message().to_string())
        .unwrap_or_else(|| e.to_string())
}

impl Pg {
    pub fn open(p: &Profile, password: Option<&str>, db: &str) -> Result<Self> {
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(error)?;
        let mut config = Config::new();
        config
            .host(&p.host)
            .port(p.port)
            .user(&p.user)
            .dbname(if db.is_empty() { "postgres" } else { db })
            .connect_timeout(std::time::Duration::from_secs(8))
            .ssl_mode(if p.tls {
                SslMode::Require
            } else {
                SslMode::Disable
            });
        if let Some(value) = password {
            config.password(value);
        }
        let tls = MakeTlsConnector::new(native_tls::TlsConnector::new().map_err(error)?);
        let (client, connection) = runtime.block_on(config.connect(tls)).map_err(pg_error)?;
        runtime.spawn(connection);
        Ok(Self { client, runtime })
    }
}

// Send the value in PostgreSQL text format. The server infers the actual type
// from the SET or WHERE clause, including dates, numerics and UUIDs.
#[derive(Debug)]
struct Text(Cell);
impl ToSql for Text {
    fn to_sql(
        &self,
        _: &Type,
        out: &mut BytesMut,
    ) -> std::result::Result<IsNull, Box<dyn std::error::Error + Send + Sync>> {
        match &self.0 {
            Some(value) => {
                out.extend_from_slice(value.as_bytes());
                Ok(IsNull::No)
            }
            None => Ok(IsNull::Yes),
        }
    }
    fn accepts(_: &Type) -> bool {
        true
    }
    fn encode_format(&self, _: &Type) -> Format {
        Format::Text
    }
    tokio_postgres::types::to_sql_checked!();
}

impl Session for Pg {
    fn databases(&mut self) -> Result<Vec<String>> {
        let rows = self
            .runtime
            .block_on(self.client.query(
                "SELECT datname::text FROM pg_database WHERE datallowconn
            AND NOT datistemplate AND has_database_privilege(datname, 'CONNECT') ORDER BY datname",
                &[],
            ))
            .map_err(pg_error)?;
        Ok(rows.into_iter().map(|r| r.get(0)).collect())
    }

    fn tables(&mut self) -> Result<Vec<Table>> {
        let rows = self.runtime.block_on(self.client.query("SELECT table_schema::text, table_name::text, table_type='VIEW'
            FROM information_schema.tables WHERE table_schema NOT IN ('pg_catalog','information_schema')
            AND table_schema NOT LIKE 'pg_toast%' ORDER BY table_schema, table_name", &[])).map_err(pg_error)?;
        Ok(rows
            .into_iter()
            .map(|r| Table {
                schema: r.get(0),
                name: r.get(1),
                view: r.get(2),
            })
            .collect())
    }

    fn describe(&mut self, table: &Table) -> Result<Structure> {
        if table.schema.is_empty() {
            return Err("缺少 PostgreSQL 模式名".into());
        }
        let args: &[&(dyn ToSql + Sync)] = &[&table.schema, &table.name];
        let rows = self.runtime.block_on(self.client.query("SELECT a.attname::text, format_type(a.atttypid,a.atttypmod), NOT a.attnotnull,
            COALESCE(k.ord,0)::int, a.attgenerated<>'' OR a.atttypid='bytea'::regtype
            FROM pg_class t JOIN pg_namespace n ON t.relnamespace=n.oid JOIN pg_attribute a ON a.attrelid=t.oid
            LEFT JOIN pg_index i ON i.indrelid=t.oid AND i.indisprimary
            LEFT JOIN LATERAL unnest(i.indkey) WITH ORDINALITY k(num,ord) ON k.num=a.attnum AND k.ord<=i.indnkeyatts
            WHERE n.nspname::text=$1 AND t.relname::text=$2 AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum",args)).map_err(pg_error)?;
        let columns = rows
            .into_iter()
            .map(|r| Column {
                name: r.get(0),
                data_type: r.get(1),
                nullable: r.get(2),
                pk: r.get::<_, i32>(3) as usize,
                read_only: r.get(4),
            })
            .collect();
        let rows = self.runtime.block_on(self.client.query("SELECT idx.relname::text, i.indisunique, pg_get_indexdef(idx.oid)
            FROM pg_index i JOIN pg_class idx ON idx.oid=i.indexrelid JOIN pg_class t ON t.oid=i.indrelid
            JOIN pg_namespace n ON n.oid=t.relnamespace WHERE n.nspname::text=$1 AND t.relname::text=$2 ORDER BY idx.relname",args)).map_err(pg_error)?;
        let indexes = rows
            .into_iter()
            .map(|r| Index {
                name: r.get(0),
                unique: r.get(1),
                definition: r.get(2),
            })
            .collect();
        Ok(Structure { columns, indexes })
    }

    fn query(&mut self, sql: &str) -> Result<Grid> {
        self.runtime.block_on(async {
            let mut stream = Box::pin(self.client.simple_query_raw(sql).await.map_err(pg_error)?);
            let mut grid = Grid::default();
            let mut completed = false;
            while let Some(message) = stream.try_next().await.map_err(pg_error)? {
                if completed {
                    grid = Grid::default();
                    completed = false;
                }
                match message {
                    SimpleQueryMessage::RowDescription(columns) => {
                        grid.columns = columns.iter().map(|c| c.name().to_string()).collect();
                    }
                    SimpleQueryMessage::Row(row) => {
                        if grid.rows.len() >= MAX_ROWS {
                            grid.truncated = true;
                            continue;
                        }
                        grid.rows.push(
                            (0..row.len())
                                .map(|i| row.get(i).map(String::from))
                                .collect(),
                        );
                    }
                    SimpleQueryMessage::CommandComplete(count) => {
                        if grid.columns.is_empty() {
                            grid.affected = Some(count);
                        }
                        completed = true;
                    }
                    _ => (),
                }
            }
            Ok(grid)
        })
    }

    fn update(&mut self, sql: &str, params: Vec<Cell>) -> Result<()> {
        self.runtime.block_on(async {
            let tx = self.client.transaction().await.map_err(pg_error)?;
            let count = tx
                .execute_raw(sql, params.into_iter().map(Text))
                .await
                .map_err(pg_error)?;
            check_count(count)?;
            tx.commit().await.map_err(pg_error)
        })
    }

    fn is_connection_error(&self, message: &str) -> bool {
        likely_connection_error(message)
    }
}
