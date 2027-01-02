use super::super::Transfer;
use db_core::{
    sync::{Object, TableDef},
    Cell, Driver, Result,
};
use std::collections::BTreeMap;

type Catalog = BTreeMap<(String, String), TableDef>;

// Extra fields are read in bulk, keeping the shared describe model and its
// public MCP/IPC shape unchanged. Never interpolate a table name into a lookup.
fn scan(
    conn: &mut dyn Transfer,
    sql: &str,
    mut visit: impl FnMut(&[Cell]) -> Result<()>,
) -> Result<()> {
    let mut left = 32usize << 20;
    conn.stream(sql, &mut |row, _| {
        left = left
            .checked_sub(row.len() * 32 + row.iter().flatten().map(String::len).sum::<usize>())
            .ok_or("结构目录超过 32 MiB")?;
        visit(&row)
    })
}
fn text(row: &[Cell], i: usize) -> Result<&str> {
    row.get(i)
        .and_then(Option::as_deref)
        .ok_or_else(|| "目录缺少必要字段，请刷新结构".into())
}
fn object(definition: String, constraint: bool) -> Object {
    Object {
        definition,
        constraint,
    }
}

pub(super) fn read(conn: &mut dyn Transfer, driver: Driver, dump: bool) -> Result<Vec<TableDef>> {
    let tables = conn
        .tables()?
        .into_iter()
        .filter(|t| !t.view)
        .collect::<Vec<_>>();
    if tables.len() > 2000 {
        return Err("单库对比最多 2000 张表".into());
    }
    let mut defs = Catalog::new();
    let mut remaining = 32usize << 20;
    for table in tables {
        let structure = conn.describe(&table)?;
        let indexes = structure
            .indexes
            .into_iter()
            .map(|i| {
                let implicit = driver == Driver::Sqlite && i.name.starts_with("sqlite_autoindex_");
                let definition = if driver == Driver::Mysql && i.unique {
                    format!("UNIQUE {}", i.definition)
                } else {
                    i.definition
                };
                (i.name, object(definition, implicit))
            })
            .collect();
        let (create, after) = if dump {
            let ddl = conn.ddl(&table)?;
            remaining = remaining
                .checked_sub(
                    ddl.create.len() + ddl.after.iter().map(|(_, s)| s.len()).sum::<usize>(),
                )
                .ok_or("结构脚本超过 32 MiB")?;
            (ddl.create, ddl.after)
        } else {
            Default::default()
        };
        defs.insert(
            (table.schema.clone(), table.name.clone()),
            TableDef {
                table,
                columns: structure.columns,
                indexes,
                create,
                after,
                defaults: BTreeMap::new(),
                special: BTreeMap::new(),
                primary_name: String::new(),
                foreign: BTreeMap::new(),
                parents: vec![],
                prevent_rebuild: false,
            },
        );
    }
    match driver {
        Driver::Postgres => postgres(conn, &mut defs)?,
        Driver::Sqlite => sqlite(conn, &mut defs)?,
        Driver::Mysql => mysql(conn, &mut defs)?,
        _ => return Err("仅支持关系数据库".into()),
    }
    Ok(defs.into_values().collect())
}

fn postgres(conn: &mut dyn Transfer, defs: &mut Catalog) -> Result<()> {
    const PG_COLUMNS: &str = "SELECT n.nspname,c.relname,a.attname,pg_catalog.pg_get_expr(d.adbin,d.adrelid),a.attidentity,a.attgenerated
        FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
        JOIN pg_catalog.pg_attribute a ON a.attrelid=c.oid
        LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid=c.oid AND d.adnum=a.attnum
        WHERE a.attnum>0 AND NOT a.attisdropped AND c.relkind IN ('r','p')
          AND n.nspname NOT IN ('pg_catalog','information_schema') AND (d.oid IS NOT NULL OR a.attidentity<>'')";
    scan(conn, PG_COLUMNS, |r| {
        if let Some(def) = defs.get_mut(&(text(r, 0)?.into(), text(r, 1)?.into())) {
            let name = text(r, 2)?.to_string();
            if !text(r, 5)?.is_empty() {
                def.special
                    .insert(name, format!("GENERATED ALWAYS AS ({})", text(r, 3)?));
            } else if !text(r, 4)?.is_empty() {
                def.special.insert(
                    name,
                    format!(
                        "GENERATED {} AS IDENTITY",
                        if text(r, 4)? == "a" {
                            "ALWAYS"
                        } else {
                            "BY DEFAULT"
                        }
                    ),
                );
            } else {
                def.defaults.insert(name, text(r, 3)?.into());
            }
        }
        Ok(())
    })?;
    const PG_KEYS: &str = "SELECT n.nspname,c.relname,k.conname,k.contype,pg_catalog.pg_get_constraintdef(k.oid),p.relname
        FROM pg_catalog.pg_constraint k JOIN pg_catalog.pg_class c ON c.oid=k.conrelid
        JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
        LEFT JOIN pg_catalog.pg_class p ON p.oid=k.confrelid
        WHERE k.contype IN ('p','u','x','f') AND n.nspname NOT IN ('pg_catalog','information_schema')";
    scan(conn, PG_KEYS, |r| {
        if let Some(def) = defs.get_mut(&(text(r, 0)?.into(), text(r, 1)?.into())) {
            let name = text(r, 2)?.to_string();
            match text(r, 3)? {
                "p" => {
                    def.indexes.remove(&name);
                    def.primary_name = name;
                }
                "f" => {
                    def.parents.push(text(r, 5)?.into());
                    def.foreign.insert(name, object(text(r, 4)?.into(), true));
                }
                _ => {
                    def.indexes.insert(name, object(text(r, 4)?.into(), true));
                }
            }
        }
        Ok(())
    })
}

fn sqlite(conn: &mut dyn Transfer, defs: &mut Catalog) -> Result<()> {
    const SQLITE_COLUMNS: &str = "SELECT s.name,c.name,c.dflt_value,c.hidden FROM main.sqlite_schema s
        CROSS JOIN main.pragma_table_xinfo(s.name,'main') c WHERE s.type='table' AND (c.dflt_value IS NOT NULL OR c.hidden<>0)";
    scan(conn, SQLITE_COLUMNS, |r| {
        if let Some(def) = defs.get_mut(&(String::new(), text(r, 0)?.into())) {
            let name = text(r, 1)?.to_string();
            if let Some(value) = &r[2] {
                def.defaults.insert(name.clone(), value.clone());
            }
            if text(r, 3)? != "0" {
                def.special.insert(name, "GENERATED".into());
            }
        }
        Ok(())
    })?;
    const SQLITE_KEYS: &str = "SELECT s.name,i.name FROM main.sqlite_schema s CROSS JOIN main.pragma_index_list(s.name,'main') i
        WHERE s.type='table' AND i.origin='pk' UNION ALL SELECT tbl_name,NULL FROM main.sqlite_schema WHERE type='trigger'";
    scan(conn, SQLITE_KEYS, |r| {
        if let Some(def) = defs.get_mut(&(String::new(), text(r, 0)?.into())) {
            if let Some(name) = &r[1] {
                def.indexes.remove(name);
            } else {
                def.prevent_rebuild = true
            }
        }
        Ok(())
    })?;
    foreign(
        conn,
        defs,
        Driver::Sqlite,
        r#"SELECT s.name,f.id,f."from",f."table",f."to",f.on_update,f.on_delete
        FROM main.sqlite_schema s CROSS JOIN main.pragma_foreign_key_list(s.name,'main') f
        WHERE s.type='table' ORDER BY s.name,f.id,f.seq"#,
    )
}

fn mysql(conn: &mut dyn Transfer, defs: &mut Catalog) -> Result<()> {
    scan(
        conn,
        "SELECT TABLE_NAME,COLUMN_NAME,COLUMN_DEFAULT,EXTRA,GENERATION_EXPRESSION
        FROM information_schema.COLUMNS WHERE TABLE_SCHEMA=DATABASE()",
        |r| {
            if let Some(def) = defs.get_mut(&(String::new(), text(r, 0)?.into())) {
                let name = text(r, 1)?.to_string();
                let extra = text(r, 3)?;
                if let Some(value) = &r[2] {
                    let literal = if extra.contains("DEFAULT_GENERATED") {
                        value.clone()
                    } else {
                        format!("'{}'", value.replace('\\', "\\\\").replace('\'', "''"))
                    };
                    def.defaults.insert(name.clone(), literal);
                }
                let extra = extra.replace("DEFAULT_GENERATED", "").trim().to_owned();
                if !extra.is_empty() {
                    let attr = if extra.contains("GENERATED") {
                        format!("{extra} ({})", text(r, 4)?)
                    } else {
                        extra
                    };
                    def.special.insert(name, attr);
                }
            }
            Ok(())
        },
    )?;
    // SHOW CREATE emits one native index clause per line, preserving prefix
    // lengths, expression parts, sort directions and the index method.
    for def in defs.values_mut() {
        def.indexes.remove("PRIMARY");
        for (name, index) in &mut def.indexes {
            let key = Driver::Mysql.dialect().quote_identifier(name)?;
            let clause = def.create.lines().map(str::trim).find_map(|line| {
                ["", "UNIQUE ", "FULLTEXT ", "SPATIAL "]
                    .into_iter()
                    .find_map(|kind| {
                        line.strip_prefix(&format!("{kind}KEY {key} ")).map(|rest| {
                            format!(
                                "{kind}INDEX {key} ON {} {}",
                                Driver::Mysql.qualified(&def.table),
                                rest.trim_end_matches(',')
                            )
                        })
                    })
            });
            index.definition = if let Some(clause) = clause {
                format!("CREATE {clause}")
            } else {
                format!("未解析 · {}", index.definition)
            };
        }
    }
    foreign(
        conn,defs,Driver::Mysql,
        "SELECT k.TABLE_NAME,k.CONSTRAINT_NAME,k.COLUMN_NAME,k.REFERENCED_TABLE_NAME,
        k.REFERENCED_COLUMN_NAME,r.UPDATE_RULE,r.DELETE_RULE FROM information_schema.KEY_COLUMN_USAGE k
        JOIN information_schema.REFERENTIAL_CONSTRAINTS r ON r.CONSTRAINT_SCHEMA=k.TABLE_SCHEMA
          AND r.TABLE_NAME=k.TABLE_NAME AND r.CONSTRAINT_NAME=k.CONSTRAINT_NAME
        WHERE k.TABLE_SCHEMA=DATABASE() AND k.REFERENCED_TABLE_SCHEMA=DATABASE()
        ORDER BY BINARY k.TABLE_NAME,BINARY k.CONSTRAINT_NAME,k.ORDINAL_POSITION")
}

fn foreign(conn: &mut dyn Transfer, defs: &mut Catalog, d: Driver, sql: &str) -> Result<()> {
    #[derive(Default)]
    struct Key {
        cols: Vec<String>,
        references: Vec<String>,
        actions: String,
    }
    let mut keys = BTreeMap::new();
    scan(conn, sql, |r| {
        let key = keys
            .entry((
                text(r, 0)?.to_owned(),
                text(r, 1)?.to_owned(),
                text(r, 3)?.to_owned(),
            ))
            .or_insert_with(Key::default);
        key.cols.push(d.dialect().quote_identifier(text(r, 2)?)?);
        if let Some(name) = &r[4] {
            key.references.push(d.dialect().quote_identifier(name)?)
        }
        key.actions = format!("ON UPDATE {} ON DELETE {}", text(r, 5)?, text(r, 6)?);
        Ok(())
    })?;
    for ((name, id, parent), key) in keys {
        if d == Driver::Sqlite {
            if let Some(def) = defs
                .values_mut()
                .find(|t| t.table.name.eq_ignore_ascii_case(&parent))
            {
                def.prevent_rebuild = true;
            }
        }
        if let Some(def) = defs.get_mut(&(String::new(), name)) {
            let cols = key.cols.join(", ");
            let references = if key.references.is_empty() {
                String::new()
            } else {
                format!(" ({})", key.references.join(", "))
            };
            let definition = format!(
                "FOREIGN KEY ({cols}) REFERENCES {}{references} {}",
                d.dialect().quote_identifier(&parent)?,
                key.actions
            );
            // SQLite's ordinal changes when another FK is added.
            let mut id = if d == Driver::Sqlite { cols } else { id };
            while def.foreign.contains_key(&id) {
                id.push('#')
            }
            def.parents.push(parent);
            def.foreign.insert(id, object(definition, true));
        }
    }
    Ok(())
}
