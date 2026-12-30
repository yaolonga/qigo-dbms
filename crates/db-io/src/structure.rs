//! Represent one db-core Structure as a stream of metadata records.
//! Index definitions are opaque text and never executed as SQL.

use crate::Row;

pub fn headers() -> [String; 8] {
    ["kind", "name", "data_type", "nullable", "pk", "read_only", "unique", "definition"]
        .map(String::from)
}

/// Preserve the one-based primary-key position, including zero for non-key columns.
pub fn column(name: &str, data_type: &str, nullable: bool, pk: usize, read_only: bool) -> Row {
    vec![
        Some("column".into()),
        Some(name.into()),
        Some(data_type.into()),
        Some(nullable.to_string()),
        Some(pk.to_string()),
        Some(read_only.to_string()),
        None,
        None,
    ]
}

pub fn index(name: &str, unique: bool, definition: &str) -> Row {
    vec![
        Some("index".into()),
        Some(name.into()),
        None,
        None,
        None,
        None,
        Some(unique.to_string()),
        Some(definition.into()),
    ]
}
