use super::*;
use crate::{Driver::*, Table};
use serde_json::{from_value, json, Value};

fn col(name: &str, ty: &str, pk: usize) -> Value {
    json!({"name":name,"dataType":ty,"pk":pk,"nullable":pk==0,"readOnly":false})
}
fn table() -> Table {
    Table {
        schema: String::new(),
        name: "a\"b".into(),
        view: false,
    }
}
fn def() -> TableDef {
    from_value(json!({"table":table(),"columns":[col("id","integer",1),col("x\"y","text",0)]}))
        .unwrap()
}
#[test]
fn schema_changes_cover_all_objects_and_quote_ddl() {
    let mut a = def();
    let mut b = def();
    a.table.schema = "p\"g".into();
    b.table.schema = a.table.schema.clone();
    a.columns[1].nullable = false;
    a.defaults.insert("x\"y".into(), "'O''Brien'".into());
    b.columns[1].data_type = "varchar(30)".into();
    b.columns[0].pk = 0;
    b.indexes.insert(
        "i\"x".into(),
        Object {
            definition: "old".into(),
            constraint: false,
        },
    );
    a.foreign.insert(
        "f\"k".into(),
        Object {
            definition: "FOREIGN KEY (id) REFERENCES other(id)".into(),
            constraint: true,
        },
    );
    let diff = compare_schema(Postgres, Postgres, vec![a], vec![b]).unwrap();
    let changes = diff.differences;
    assert_eq!(changes.len(), 4);
    let ddl = changes
        .iter()
        .flat_map(|d| &d.steps)
        .map(|(_, stmt)| stmt.as_str())
        .collect::<Vec<_>>()
        .join(";");
    assert!(ddl.contains(r#"ALTER TABLE "p""g"."a""b" ALTER COLUMN "x""y" TYPE text"#));
    assert!(ddl.contains("SET NOT NULL") && ddl.contains("SET DEFAULT 'O''Brien'"));
    assert!(ddl.contains(r#"ADD PRIMARY KEY ("id")"#));
    assert!(ddl.contains(r#"DROP INDEX "p""g"."i""x""#));
    assert!(ddl.contains(r#"ADD CONSTRAINT "f""k" FOREIGN KEY"#));
    assert!(changes.iter().filter(|c| c.kind != "新增").all(|c| c.risky));
}
#[test]
fn mysql_escaped_create_and_drop_are_directional() {
    let mut a = def();
    a.table.name = "t`ick".into();
    let changes = compare_schema(Mysql, Mysql, vec![a], vec![def()])
        .unwrap()
        .differences;
    assert_eq!(changes.len(), 2);
    assert!(changes
        .iter()
        .any(|c| c.risky && c.steps[0].1.starts_with("DROP TABLE")));
    assert!(changes
        .iter()
        .any(|c| !c.risky && c.steps[0].1.starts_with("CREATE TABLE `t``ick`")));
}
#[test]
fn cross_dialect_mapping_never_copies_unknown_sql() {
    assert_eq!(map_type("bigint unsigned", Postgres), "DECIMAL(20,0)");
    assert_eq!(map_type("numeric(12, 2)", Mysql), "DECIMAL(12,2)");
    assert_eq!(map_type("character varying(30)", Mysql), "VARCHAR(30)");
    assert_eq!(map_type("datetime", Postgres), "TIMESTAMP");
    assert_eq!(map_type("BYTEA", Mysql), "BLOB");
    assert_eq!(map_type("boolean", Sqlite), "INTEGER");
    let mut a = def();
    a.columns[1].data_type = "TEXT); DROP TABLE orders;--".into();
    let diff = compare_schema(Sqlite, Postgres, vec![a], vec![]).unwrap();
    let item = &diff.differences[0];
    assert!(
        item.risky && !item.steps[1].1.contains("DROP") && item.steps[1].1.contains("\"public\".")
    );
    assert!(!diff.notes.is_empty());
}
fn rows(values: Value) -> Rows {
    from_value(
        json!({"columns":[col("b","TEXT",2),col("n","TEXT",0),col("a","TEXT",1)],"rows":values}),
    )
    .unwrap()
}
#[test]
fn full_composite_key_and_null_vs_empty_use_bound_parameters() {
    let src = rows(json!([
        ["b,c", "", "a"],
        ["c", "literal'", "a,b"],
        ["0", "", "9007199254740993"]
    ]));
    let mut dst = rows(json!([
        ["b,c", null, "a"],
        ["0", "", "9007199254740993"],
        ["1", "X", "a"]
    ]));
    dst.columns.swap(0, 1);
    for row in &mut dst.rows {
        row.swap(0, 1)
    }
    let diff = compare_rows(Postgres, &table(), src, dst, 10).unwrap();
    assert_eq!((diff.inserts, diff.updates, diff.deletes), (1, 1, 1));
    assert_eq!(diff.keys, ["a", "b"]);
    assert!(diff.samples[1]
        .sql
        .ends_with(r#"SET "n" = $1 WHERE "a" = $2 AND "b" = $3"#));
    assert_eq!(
        diff.samples[1].params,
        [Some("".into()), Some("a".into()), Some("b,c".into())]
    );
    assert!(!diff.samples[0].sql.contains("literal"));
    let mut writes = vec![];
    diff.write_batches(Postgres, &table(), false, |w| {
        writes.push(w);
        Ok(())
    })
    .unwrap();
    assert_eq!(writes.len(), 2);
}
#[test]
fn keyless_multiset_retains_duplicates_and_rejects_writes() {
    let mut src = rows(json!([["a", "a", "a"], ["a", "a", "a"]]));
    for c in &mut src.columns {
        c.pk = 0
    }
    let mut dst = src.clone();
    dst.rows[1][1] = None;
    let diff = compare_rows(Sqlite, &table(), src.clone(), dst.clone(), 100).unwrap();
    assert_eq!((diff.inserts, diff.updates, diff.deletes), (1, 0, 1));
    assert!(diff
        .write_batches(Sqlite, &table(), true, |_| Ok(()))
        .is_err());
    dst.rows.resize(1001, vec![None; 3]);
    assert!(compare_rows(Sqlite, &table(), src, dst, 10000)
        .unwrap_err()
        .contains("1000"));
}
#[test]
fn duplicate_null_and_mismatched_keys_cannot_generate_dml() {
    for values in [
        json!([[null, "", "x"]]),
        json!([["x", "a", "x"], ["x", "b", "x"]]),
    ] {
        assert!(compare_rows(Sqlite, &table(), rows(values), rows(json!([])), 100).is_err());
    }
    let mut other = rows(json!([]));
    other.columns[0].pk = 0;
    assert!(compare_rows(Sqlite, &table(), rows(json!([])), other, 1).is_err());
}
