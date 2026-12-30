use crate::{Cell, Column, Driver, Edit, Result, Structure, Table};

impl Driver {
    pub fn quote(self, name: &str) -> String {
        let q = if self == Driver::Mysql { '`' } else { '"' };
        format!("{q}{}{q}", name.replace(q, &format!("{q}{q}")))
    }

    pub fn qualified(self, table: &Table) -> String {
        let name = self.quote(&table.name);
        if table.schema.is_empty() {
            name
        } else {
            format!("{}.{name}", self.quote(&table.schema))
        }
    }

    fn parameter(self, position: usize) -> String {
        if self == Driver::Postgres {
            format!("${}", position)
        } else {
            "?".to_owned()
        }
    }

    pub fn page_sql(
        self,
        table: &Table,
        structure: &Structure,
        page: u32,
        size: u32,
    ) -> Result<String> {
        if page == 0 || !(1..=500).contains(&size) {
            return Err("页码或分页大小无效".into());
        }
        let keys = structure
            .keys()
            .iter()
            .map(|c| self.quote(&c.name))
            .collect::<Vec<_>>();
        let order = if keys.is_empty() {
            String::new()
        } else {
            format!(" ORDER BY {}", keys.join(", "))
        };
        let offset = u64::from(page - 1) * u64::from(size);
        Ok(format!(
            "SELECT * FROM {}{order} LIMIT {size} OFFSET {offset}",
            self.qualified(table)
        ))
    }

    /// Column and key names are checked against a fresh server-side schema.
    pub fn update_sql(
        self,
        table: &Table,
        structure: &Structure,
        edit: &Edit,
    ) -> Result<(String, Vec<Cell>)> {
        let column = structure
            .columns
            .iter()
            .find(|c| c.name == edit.column)
            .ok_or("列不存在")?;
        let keys = structure.keys();
        if table.view || column.pk != 0 || column.read_only {
            return Err("视图、主键、生成列或二进制列不可编辑".into());
        }
        if edit.value.is_none() && !column.nullable {
            return Err("该列不能设为 NULL".into());
        }
        if keys.is_empty() || keys.len() != edit.keys.len() {
            return Err("需要完整的主键才能编辑".into());
        }
        let mut values = vec![edit.value.clone()];
        let mut conditions = Vec::new();
        for key in keys {
            if key.read_only {
                return Err("无法用该类型的主键定位".into());
            }
            let value = edit.keys.get(&key.name).ok_or("缺少主键值")?;
            values.push(Some(value.clone()));
            conditions.push(format!(
                "{} = {}",
                self.quote(&key.name),
                self.parameter(values.len())
            ));
        }
        Ok((
            format!(
                "UPDATE {} SET {} = {} WHERE {}",
                self.qualified(table),
                self.quote(&column.name),
                self.parameter(1),
                conditions.join(" AND ")
            ),
            values,
        ))
    }
}

impl Structure {
    pub fn keys(&self) -> Vec<&Column> {
        let mut keys: Vec<_> = self.columns.iter().filter(|c| c.pk > 0).collect();
        keys.sort_by_key(|c| c.pk);
        keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn model() -> (Table, Structure, Edit) {
        let table = Table {
            name: "order".into(),
            schema: "public".into(),
            view: false,
        };
        let columns = [("id", 2), ("org", 1), ("value", 0)]
            .into_iter()
            .map(|(name, pk)| Column {
                name: name.into(),
                pk,
                nullable: true,
                data_type: "TEXT".into(),
                read_only: false,
            })
            .collect();
        let edit = Edit {
            column: "value".into(),
            value: Some("O'Brien".into()),
            keys: [("id".into(), "9".into()), ("org".into(), "a".into())].into(),
        };
        (
            table,
            Structure {
                columns,
                indexes: vec![],
            },
            edit,
        )
    }

    #[test]
    fn quotes_and_binds_composite_key_in_schema_order() {
        let (t, s, e) = model();
        let (sql, params) = Driver::Postgres.update_sql(&t, &s, &e).unwrap();
        assert_eq!(
            sql,
            r#"UPDATE "public"."order" SET "value" = $1 WHERE "org" = $2 AND "id" = $3"#
        );
        assert_eq!(
            params,
            [Some("O'Brien".into()), Some("a".into()), Some("9".into())]
        );
        assert_eq!(Driver::Mysql.quote("a`b"), "`a``b`");
        assert_eq!(Driver::Sqlite.quote("a\"b"), "\"a\"\"b\"");
        assert!(Driver::Mysql
            .page_sql(&t, &s, 2, 25)
            .unwrap()
            .ends_with("ORDER BY `org`, `id` LIMIT 25 OFFSET 25"));
        assert!(Driver::Mysql.page_sql(&t, &s, 0, 25).is_err());
    }

    #[test]
    fn refuses_partial_keys_and_key_edits() {
        let (t, mut s, mut e) = model();
        e.column = "id".into();
        assert!(Driver::Mysql.update_sql(&t, &s, &e).is_err());
        e.column = "value".into();
        e.keys.remove("org");
        assert!(Driver::Sqlite.update_sql(&t, &s, &e).is_err());
        s.columns.iter_mut().for_each(|c| c.pk = 0);
        e.keys.clear();
        assert!(Driver::Sqlite.update_sql(&t, &s, &e).is_err());
    }
}

#[cfg(test)]
mod read_only_tests {
    use super::*;
    #[test]
    fn views_generated_columns_and_not_null_are_guarded() {
        let mut table = Table {
            schema: String::new(),
            name: "t".into(),
            view: true,
        };
        let column = |name: &str, pk| Column {
            name: name.into(),
            data_type: "text".into(),
            nullable: false,
            pk,
            read_only: false,
        };
        let mut schema = Structure {
            columns: vec![column("id", 1), column("label", 0)],
            indexes: vec![],
        };
        let mut edit = Edit {
            column: "label".into(),
            value: Some("abc".into()),
            keys: [("id".into(), "1".into())].into(),
        };
        assert!(Driver::Sqlite.update_sql(&table, &schema, &edit).is_err());
        table.view = false;
        assert!(Driver::Sqlite.update_sql(&table, &schema, &edit).is_ok());
        schema.columns[1].read_only = true;
        assert!(Driver::Sqlite.update_sql(&table, &schema, &edit).is_err());
        schema.columns[1].read_only = false;
        edit.value = None;
        assert!(Driver::Sqlite.update_sql(&table, &schema, &edit).is_err());
    }
}
