use db_core::{Column, DatabaseKind, Index, Response, Structure, Table};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

fn round_trip<T: DeserializeOwned + serde::Serialize>(model: &T) -> T {
    let bytes = serde_json::to_vec(model).unwrap();
    let decoded = serde_json::from_slice::<T>(&bytes).unwrap();
    assert_eq!(serde_json::to_vec(&decoded).unwrap(), bytes);
    decoded
}

fn column(name: &str, data_type: &str, pk: usize) -> Column {
    Column {
        name: name.into(),
        data_type: data_type.into(),
        nullable: pk == 0,
        pk,
        read_only: false,
    }
}

#[test]
fn zero_columns_and_indexes_are_explicit_empty_arrays() {
    let wire = serde_json::to_value(Structure::default()).unwrap();
    assert_eq!(wire, json!({"columns": [], "indexes": []}));
    let empty: Structure = serde_json::from_value(wire).unwrap();
    assert!(empty.columns.is_empty());
    assert!(empty.indexes.is_empty());
    assert!(empty.keys().is_empty());
}

#[test]
fn column_and_index_accept_the_existing_wire_names() {
    let column = json!({
        "name": "金额", "dataType": "dEcImAl(30,10)", "nullable": false,
        "pk": 2, "readOnly": true
    });
    let decoded: Column = serde_json::from_value(column.clone()).unwrap();
    assert_eq!(decoded.data_type, "dEcImAl(30,10)");
    assert!(decoded.read_only);
    assert_eq!(serde_json::to_value(decoded).unwrap(), column);

    let index = json!({"name": "唯一键", "unique": true, "definition": ""});
    let decoded: Index = serde_json::from_value(index.clone()).unwrap();
    assert!(decoded.unique);
    assert!(decoded.definition.is_empty());
    assert_eq!(serde_json::to_value(decoded).unwrap(), index);
}

#[test]
fn describe_response_preserves_duplicate_labels_and_index_order() {
    let mut generated = column("金额", "Numeric(30, 10)", 0);
    generated.read_only = true;
    let definition = "CREATE INDEX \"索引🧭\" ON \"账单\"\r\n(\"金额\", 'a\\b')";
    let response = Response::Structure(Structure {
        columns: vec![
            column("金额", "TEXT", 0),
            generated,
            column("Amount", "int", 0),
        ],
        indexes: vec![
            Index {
                name: "索引🧭".into(),
                unique: false,
                definition: definition.into(),
            },
            Index {
                name: "a".into(),
                unique: true,
                definition: String::new(),
            },
        ],
    });
    let bytes = serde_json::to_vec(&response).unwrap();
    let decoded: Structure = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(decoded.columns.len(), 3);
    assert_eq!(decoded.columns[0].name, decoded.columns[1].name);
    assert_eq!(decoded.columns[0].data_type, "TEXT");
    assert!(!decoded.columns[0].read_only);
    assert_eq!(decoded.columns[1].data_type, "Numeric(30, 10)");
    assert!(decoded.columns[1].read_only);
    assert_eq!(decoded.indexes[0].definition, definition);
    assert!(decoded.indexes[1].unique);
    assert_eq!(serde_json::to_vec(&decoded).unwrap(), bytes);
}

#[test]
fn key_order_is_independent_of_column_order_after_decoding() {
    let decoded = round_trip(&Structure {
        columns: vec![
            column("编号", "BIGINT", 2),
            column("备注", "text", 0),
            column("租户", "uuid", 1),
        ],
        indexes: vec![],
    });
    let keys: Vec<_> = decoded.keys().into_iter().map(|c| c.name.as_str()).collect();
    assert_eq!(keys, ["租户", "编号"]);
    assert_eq!(decoded.columns[0].name, "编号");
    assert!(decoded.columns[1].nullable);
}

#[test]
fn display_fallback_never_rewrites_native_or_unknown_types() {
    let dialect = DatabaseKind::Postgres.dialect();
    for native in [
        "BLOB",
        "blob",
        "bLoB",
        "  VarChar(42)  ",
        "\"自定义\".Vector_X[]",
        "",
        "\t\u{3000}",
    ] {
        let decoded = round_trip(&column("列", native, 0));
        assert_eq!(decoded.data_type, native);
        let display = dialect.column_type_or_text(Some(&decoded.data_type));
        let expected = if native.trim().is_empty() { "TEXT" } else { native };
        assert_eq!(display, expected);
        assert!(!decoded.read_only);
        assert!(decoded.nullable);
    }
    assert_eq!(dialect.column_type_or_text(None), "TEXT");
}

#[test]
fn unicode_table_names_bind_as_received_including_combining_marks() {
    let d = DatabaseKind::Postgres.dialect();
    let schema = "财务🧾";
    let names = ["Café\"表", "Cafe\u{301}\"表"];
    let tables = vec![
        d.table_from_metadata(schema, names[0], "Base Table")
            .unwrap(),
        d.table_from_metadata(schema, names[1], "vIeW").unwrap(),
    ];
    let decoded = round_trip(&tables);
    assert!(!decoded[0].view);
    assert!(decoded[1].view);
    for (table, name) in decoded.iter().zip(names) {
        assert_eq!(d.columns_query(table).unwrap().params, [schema, name]);
        assert_eq!(d.indexes_query(table).unwrap().params, [schema, name]);
    }
}

#[test]
fn long_names_survive_json_but_checked_queries_reject_them_without_truncating() {
    let long = "界".repeat(4096);
    let structure = round_trip(&Structure {
        columns: vec![column(&long, "text", 1)],
        indexes: vec![Index {
            name: long.clone(),
            unique: false,
            definition: String::new(),
        }],
    });
    assert_eq!(structure.columns[0].name, long);
    assert_eq!(structure.indexes[0].name, long);
    for kind in [
        DatabaseKind::Postgres,
        DatabaseKind::Mysql,
        DatabaseKind::Dm,
        DatabaseKind::Sqlite,
    ] {
        let d = kind.dialect();
        let schema = if d.metadata_sql().requires_schema {
            "库"
        } else {
            ""
        };
        let valid = d.table_from_metadata(schema, "表", "TABLE").unwrap();
        let table = round_trip(&Table {
            name: long.clone(),
            ..valid.clone()
        });
        assert_eq!(table.name, long);
        // The legacy binder has no protocol and returns the complete name.
        let params = d.metadata_sql().table_params(&table).unwrap();
        assert_eq!(params.last().copied(), Some(long.as_str()));
        assert!(d.columns_query(&table).is_err());
        assert!(d.indexes_query(&table).is_err());
        assert!(d.page_sql(&valid, &structure, 1, 10).is_err());
        assert!(d.quote_identifier(&structure.indexes[0].name).is_err());
    }
}

fn check_required_fields<T: DeserializeOwned + std::fmt::Debug>(wire: Value) {
    serde_json::from_value::<T>(wire.clone()).unwrap();
    for key in wire.as_object().unwrap().keys() {
        let mut partial = wire.clone();
        partial.as_object_mut().unwrap().remove(key);
        let err = serde_json::from_value::<T>(partial).unwrap_err();
        assert!(err.to_string().contains(key), "{key}: {err}");

        let mut null = wire.clone();
        null[key] = Value::Null;
        assert!(serde_json::from_value::<T>(null).is_err(), "{key}");
    }
}

#[test]
fn missing_or_null_fields_do_not_invent_metadata() {
    check_required_fields::<Table>(json!({"schema": "", "name": "表", "view": true}));
    check_required_fields::<Column>(json!({
        "name": "值", "dataType": "", "nullable": true, "pk": 0, "readOnly": true
    }));
    check_required_fields::<Index>(json!({"name": "idx", "unique": false, "definition": ""}));
    check_required_fields::<Structure>(json!({"columns": [], "indexes": []}));
}

#[test]
fn malformed_nested_entries_fail_the_whole_snapshot() {
    let valid = json!({
        "columns": [column("id", "int", 1), column("备注", "text", 0)],
        "indexes": [{"name": "id_idx", "unique": true, "definition": "id"}]
    });
    serde_json::from_value::<Structure>(valid.clone()).unwrap();
    for (pointer, key) in [("/columns/1", "readOnly"), ("/indexes/0", "definition")] {
        let mut broken = valid.clone();
        let item = broken.pointer_mut(pointer).unwrap().as_object_mut().unwrap();
        item.remove(key).unwrap();
        assert!(serde_json::from_value::<Structure>(broken).is_err());
    }
    for (pointer, bad) in [
        ("/columns/1/nullable", json!(1)),
        ("/columns/1/readOnly", json!("false")),
        ("/indexes/0/unique", json!("true")),
        ("/indexes/0/definition", json!(["id"])),
        ("/columns", json!({})),
    ] {
        let mut broken = valid.clone();
        *broken.pointer_mut(pointer).unwrap() = bad;
        assert!(serde_json::from_value::<Structure>(broken).is_err(), "{pointer}");
    }
}

#[test]
fn pk_preserves_usize_range_and_rejects_invalid_numbers() {
    let max = column("id", "BIGINT", usize::MAX);
    assert_eq!(round_trip(&max).pk, usize::MAX);
    for pk in ["-1", "1.5", "\"1\"", "18446744073709551616"] {
        let input = format!(
            r#"{{"name":"id","dataType":"int","nullable":false,"pk":{pk},"readOnly":false}}"#
        );
        assert!(serde_json::from_str::<Column>(&input).is_err(), "{pk}");
    }
}

#[test]
fn repeated_json_fields_are_errors_even_when_the_values_agree() {
    let repeated = r#"{"columns":[],"indexes":[],"columns":[]}"#;
    assert!(serde_json::from_str::<Structure>(repeated).is_err());
    let conflicting = r#"{
        "name":"c","dataType":"text","nullable":false,"pk":0,"readOnly":true,"readOnly":false
    }"#;
    assert!(serde_json::from_str::<Column>(conflicting).is_err());
}

#[test]
fn extra_fields_are_ignored_but_cannot_replace_required_camel_case_names() {
    let original = json!(column("值", "text", 0));
    let mut extended = original.clone();
    extended["comment"] = json!("附加说明");
    let decoded: Column = serde_json::from_value(extended).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), original);
    for (wire, rust) in [("dataType", "data_type"), ("readOnly", "read_only")] {
        let mut renamed = original.clone();
        let value = renamed.as_object_mut().unwrap().remove(wire).unwrap();
        renamed[rust] = value;
        assert!(serde_json::from_value::<Column>(renamed).is_err());
    }
}
