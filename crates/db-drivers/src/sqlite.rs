use super::*;
use fallible_iterator::FallibleIterator;
use rusqlite::{
    params_from_iter, types::ValueRef, Batch, Connection, Error as SqliteError, ErrorCode,
    OpenFlags,
};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{fs, io::ErrorKind, path::Path};

pub struct Sqlite {
    conn: Connection,
    #[cfg(unix)]
    requested_path: std::path::PathBuf,
    #[cfg(unix)]
    file_id: (u64, u64),
}

const CANNOT_OPEN: &str = "无法打开 SQLite 文件";
const MAX_FIELD_BYTES: usize = 8 * 1024 * 1024;

fn check_field_len(len: usize) -> Result<()> {
    if len > MAX_FIELD_BYTES {
        return Err("SQLite 单个文本字段不能超过 8 MiB".into());
    }
    Ok(())
}

fn decode_text(bytes: &[u8]) -> Result<&str> {
    check_field_len(bytes.len())?;
    std::str::from_utf8(bytes).map_err(|_| "SQLite 文本包含无效 UTF-8".into())
}

fn catalog_text<'a>(row: &'a rusqlite::Row<'_>, index: usize) -> Result<&'a str> {
    let ValueRef::Text(bytes) = row.get_ref(index).map_err(sqlite_error)? else {
        return Err("SQLite 目录字段类型无效".into());
    };
    let text = decode_text(bytes)?;
    // SQLite identifiers and schema SQL are consumed as C strings. Unlike
    // bound cell values, they cannot round-trip an embedded NUL.
    if text.contains('\0') {
        return Err("SQLite 目录字段包含空字符".into());
    }
    Ok(text)
}

// Automatic indexes have no CREATE statement. Check the combined size
// before appending each member rather than materializing a full group_concat.
fn automatic_index_definition(conn: &Connection, name: &str) -> Result<String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT name FROM main.pragma_index_info(?1, 'main')
             WHERE name IS NOT NULL ORDER BY seqno",
        )
        .map_err(sqlite_error)?;
    let mut rows = stmt.query([name]).map_err(sqlite_error)?;
    let mut definition = String::new();
    let mut separator = "";
    while let Some(row) = rows.next().map_err(sqlite_error)? {
        let member = catalog_text(row, 0)?;
        check_field_len(definition.len() + separator.len() + member.len())?;
        definition.push_str(separator);
        definition.push_str(member);
        separator = ", ";
    }
    Ok(definition)
}

// Clipboard text can include a BOM, zero-width space or word joiner.
// Ignore these only when recognizing reserved spellings, never when opening.
fn is_path_mark(c: char) -> bool {
    matches!(c, '\u{feff}' | '\u{200b}' | '\u{2060}')
}

fn path_token_is(input: &str, token: &str) -> bool {
    input
        .chars()
        .filter(|&c| !is_path_mark(c))
        .map(|c| c.to_ascii_lowercase())
        .eq(token.chars())
}

fn validate_path(path: &str) -> Result<()> {
    // Keep ordinary RTL text and joiners. Reject line breaks, explicit
    // bidi controls and the deprecated formatting controls U+206A..U+206F.
    if path.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '\u{061c}'
                    | '\u{200e}' | '\u{200f}'
                    | '\u{2028}'..='\u{202e}'
                    | '\u{2066}'..='\u{206f}'
            )
    }) {
        return Err("SQLite 文件路径包含无效字符".into());
    }
    // Only classify the trimmed spelling. Open the original filesystem path.
    let trimmed = path.trim_matches(|c: char| c.is_whitespace() || is_path_mark(c));
    if path_token_is(trimmed, ":memory:") {
        return Err("SQLite 不支持内存库，请提供文件路径".into());
    }
    if let Some((_, uri)) = trimmed
        .split_once(':')
        .filter(|(scheme, _)| path_token_is(scheme, "file"))
    {
        // Keep the specific memory error, but never treat URI options such
        // as mode=ro as literal filename text with a writable open.
        if uri
            .get(..":memory:".len())
            .is_some_and(|s| s.eq_ignore_ascii_case(":memory:"))
            || uri.split_once('?').is_some_and(|(_, query)| {
                query
                    .split('&')
                    .any(|part| part.eq_ignore_ascii_case("mode=memory"))
            })
        {
            return Err("SQLite 不支持内存库，请提供文件路径".into());
        }
        return Err("请提供 SQLite 文件路径，不能使用 URI".into());
    }
    // SQLite can normalize away a trailing separator or dot before CREATE.
    let name = path.rsplit(std::path::is_separator).next();
    if matches!(name, Some("" | "." | "..")) {
        return Err(CANNOT_OPEN.into());
    }
    Ok(())
}

fn open_flags(path: &Path) -> Result<OpenFlags> {
    match fs::metadata(path) {
        Ok(meta) if meta.is_file() => Ok(if meta.permissions().readonly() {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        }),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            // Only a missing final component permits CREATE. SQLite's VFS
            // may otherwise resolve dangling links or fold away missing/..
            let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
            if parent.is_some_and(|p| !p.is_dir())
                || !matches!(fs::symlink_metadata(path), Err(e) if e.kind() == ErrorKind::NotFound)
            {
                return Err(CANNOT_OPEN.into());
            }
            Ok(OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE)
        }
        _ => Err(CANNOT_OPEN.into()),
    }
}

fn has_blob_affinity(declared_type: &str) -> bool {
    // SQLite tests BLOB before REAL/FLOA/DOUB, regardless of token order.
    let upper = declared_type.to_ascii_uppercase();
    if upper.contains("INT")
        || upper.contains("CHAR")
        || upper.contains("CLOB")
        || upper.contains("TEXT")
    {
        return false;
    }
    // A quoted, nonempty whitespace type has NUMERIC affinity.
    upper.is_empty() || upper.contains("BLOB")
}

fn is_blob_summary(key: &str) -> bool {
    // A non-STRICT column can contain a BLOB regardless of its declaration.
    // The edit protocol carries only the rendered string, not its storage class.
    key.strip_prefix("[二进制 · ")
        .and_then(|s| s.strip_suffix(" 字节]"))
        .and_then(|s| s.parse::<u32>().ok())
        .is_some_and(|n| key == format!("[二进制 · {n} 字节]"))
}

fn sqlite_error(sqlite_error_value: SqliteError) -> String {
    match sqlite_error_value.sqlite_error_code() {
        Some(ErrorCode::CannotOpen) => CANNOT_OPEN.into(),
        Some(ErrorCode::PermissionDenied) => "无权访问 SQLite 文件".into(),
        Some(ErrorCode::ReadOnly) => "SQLite 数据库为只读，无法写入".into(),
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => {
            "SQLite 数据库正忙，请稍后重试".into()
        }
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => {
            "SQLite 文件格式无效或已损坏".into()
        }
        Some(ErrorCode::ConstraintViolation) => "SQLite 约束冲突，操作未完成".into(),
        Some(ErrorCode::TypeMismatch) => "SQLite 类型不匹配，操作未完成".into(),
        Some(ErrorCode::DiskFull | ErrorCode::TooBig) => "SQLite 数据过大或磁盘空间不足".into(),
        Some(ErrorCode::SystemIoFailure) => "SQLite 文件读写失败".into(),
        Some(ErrorCode::OperationInterrupted) => "SQLite 操作已中断".into(),
        _ => error("SQLite 操作失败"),
    }
}

impl Sqlite {
    pub fn open(path: &str) -> Result<Self> {
        validate_path(path)?;
        let flags = open_flags(Path::new(path))?;
        let conn = Connection::open_with_flags(path, flags).map_err(sqlite_error)?;
        #[cfg(unix)]
        let opened = fs::metadata(path).map_err(|_| CANNOT_OPEN)?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .map_err(sqlite_error)?;
        Ok(Self {
            conn,
            #[cfg(unix)]
            requested_path: path.into(),
            #[cfg(unix)]
            file_id: (opened.dev(), opened.ino()),
        })
    }

    fn check_write_access(&self) -> Result<()> {
        // A pooled writable descriptor can outlive a chmod. For a connection
        // opened read-only, let SQLite enforce main's mode and allow temp writes.
        if self.conn.is_readonly("main").map_err(sqlite_error)? {
            return Ok(());
        }
        let path = self.conn.path().ok_or(CANNOT_OPEN)?;
        let meta = fs::metadata(path).map_err(|_| CANNOT_OPEN)?;
        if !meta.is_file() {
            return Err(CANNOT_OPEN.into());
        }
        #[cfg(unix)]
        {
            // SQLite resolves symlinks when opening. Both the resolved name
            // and the user's original path must still refer to the same file.
            if (meta.dev(), meta.ino()) != self.file_id {
                return Err(CANNOT_OPEN.into());
            }
            if self.requested_path != Path::new(path) {
                let current = fs::metadata(&self.requested_path).map_err(|_| CANNOT_OPEN)?;
                if (current.dev(), current.ino()) != self.file_id {
                    return Err(CANNOT_OPEN.into());
                }
            }
        }
        if meta.permissions().readonly() {
            return Err("SQLite 文件已变为只读，无法写入".into());
        }
        Ok(())
    }
}

fn first_keyword(mut sql: &str) -> &str {
    loop {
        sql = sql.trim_start_matches(|c: char| {
            c.is_ascii_whitespace() || matches!(c, ';' | '\u{feff}')
        });
        if let Some(comment) = sql.strip_prefix("--") {
            sql = comment.split_once('\n').map_or("", |(_, rest)| rest);
        } else if let Some(comment) = sql.strip_prefix("/*") {
            sql = comment.split_once("*/").map_or("", |(_, rest)| rest);
        } else {
            break;
        }
    }
    sql.split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or("")
}

// Journal PRAGMAs can also return rows but must run outside a new transaction.
fn is_dml(first: &str) -> bool {
    ["INSERT", "UPDATE", "DELETE", "REPLACE", "WITH"]
        .iter()
        .any(|word| first.eq_ignore_ascii_case(word))
}

fn read_grid(stmt: &mut rusqlite::Statement<'_>) -> Result<Grid> {
    read_bound_grid(stmt, &[])
}

fn read_bound_grid(stmt: &mut rusqlite::Statement<'_>, params: &[String]) -> Result<Grid> {
    let mut grid = Grid {
        columns: (0..stmt.column_count())
            .map(|index| {
                let name = stmt.column_name(index).map_err(sqlite_error)?;
                check_field_len(name.len())?;
                Ok(name.to_owned())
            })
            .collect::<Result<_>>()?,
        ..Grid::default()
    };
    let mut rows = stmt.query(params_from_iter(params)).map_err(sqlite_error)?;
    while let Some(row) = rows.next().map_err(sqlite_error)? {
        if grid.rows.len() >= MAX_ROWS {
            grid.truncated = true;
            break;
        }
        let mut values = Vec::with_capacity(grid.columns.len());
        for i in 0..grid.columns.len() {
            values.push(match row.get_ref(i).map_err(sqlite_error)? {
                ValueRef::Null => None,
                ValueRef::Integer(v) => Some(v.to_string()),
                ValueRef::Real(v) => Some(v.to_string()),
                ValueRef::Text(v) => Some(decode_text(v)?.to_owned()),
                ValueRef::Blob(v) => Some(binary(v)),
            });
        }
        grid.rows.push(values);
    }
    Ok(grid)
}

impl Session for Sqlite {
    fn databases(&mut self) -> Result<Vec<String>> {
        self.conn
            .query_row("SELECT count(*) FROM main.sqlite_schema", [], |_| {
                Ok(vec!["main".into()])
            })
            .map_err(sqlite_error)
    }

    fn tables(&mut self) -> Result<Vec<Table>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT name, type='view' FROM main.sqlite_schema
            WHERE type IN ('table','view') AND name NOT GLOB 'sqlite_*' ORDER BY name",
            )
            .map_err(sqlite_error)?;
        let mut rows = stmt.query([]).map_err(sqlite_error)?;
        let mut tables = Vec::new();
        while let Some(row) = rows.next().map_err(sqlite_error)? {
            tables.push(Table {
                schema: String::new(),
                name: catalog_text(row, 0)?.to_owned(),
                view: row.get(1).map_err(sqlite_error)?,
            });
        }
        Ok(tables)
    }

    fn describe(&mut self, table: &Table) -> Result<Structure> {
        if !table.schema.is_empty() {
            return Err("SQLite 仅支持 main".into());
        }
        check_field_len(table.name.len())?;
        // The PRAGMA functions interpret their object names as C strings.
        if table.name.contains('\0') {
            return Err("SQLite 表名包含空字符".into());
        }
        // Temp can shadow both PRAGMA functions and their targets. Resolve
        // the current view flag in main too, using SQLite's ASCII name rules.
        let mut stmt = self
            .conn
            .prepare(
                r#"SELECT name, type, "notnull", pk, hidden,
                          EXISTS (SELECT 1 FROM main.sqlite_schema
                                  WHERE type='view' AND name=?1 COLLATE NOCASE) AS is_view,
                          CASE WHEN pk>0 AND type='ANY' COLLATE NOCASE
                               THEN EXISTS (SELECT 1 FROM main.pragma_table_list(?1)
                                            WHERE schema='main' AND strict)
                               ELSE 0 END AS strict_any_key
                   FROM main.pragma_table_xinfo(?1, 'main')
                   WHERE hidden != 1 ORDER BY cid"#,
            )
            .map_err(sqlite_error)?;
        let mut rows = stmt.query([&table.name]).map_err(sqlite_error)?;
        let mut columns = Vec::new();
        while let Some(row) = rows.next().map_err(sqlite_error)? {
            let data_type = catalog_text(row, 1)?;
            let pk = row.get(3).map_err(sqlite_error)?;
            columns.push(Column {
                name: catalog_text(row, 0)?.to_owned(),
                nullable: !row.get::<_, bool>(2).map_err(sqlite_error)? && pk == 0,
                read_only: row.get::<_, bool>(5).map_err(sqlite_error)?
                    || row.get::<_, i32>(4).map_err(sqlite_error)? != 0
                    // STRICT ANY permits distinct keys 7 and '7' with the same display.
                    || row.get::<_, bool>(6).map_err(sqlite_error)?
                    || has_blob_affinity(data_type),
                pk,
                data_type: data_type.to_owned(),
            });
        }
        let mut stmt = self
            .conn
            .prepare(
                r#"SELECT i.name, i."unique", s.sql
                   FROM main.pragma_index_list(?, 'main') i
                   LEFT JOIN main.sqlite_schema s ON s.name=i.name AND s.type='index'"#,
            )
            .map_err(sqlite_error)?;
        let mut rows = stmt.query([&table.name]).map_err(sqlite_error)?;
        let mut indexes = Vec::new();
        while let Some(row) = rows.next().map_err(sqlite_error)? {
            let name = catalog_text(row, 0)?;
            let definition = match row.get_ref(2).map_err(sqlite_error)? {
                ValueRef::Null => automatic_index_definition(&self.conn, name)?,
                _ => catalog_text(row, 2)?.to_owned(),
            };
            indexes.push(Index {
                name: name.to_owned(),
                unique: row.get(1).map_err(sqlite_error)?,
                definition,
            });
        }
        Ok(Structure { columns, indexes })
    }

    fn select(&mut self, query: PreparedSelect) -> Result<Grid> {
        let mut stmt = self.conn.prepare(&query.sql).map_err(sqlite_error)?;
        read_bound_grid(&mut stmt, &query.params)
    }

    fn query(&mut self, sql: &str) -> Result<Grid> {
        // Reject a truncated statement before preparing even its first part.
        // Bound TEXT cells, in contrast, are passed with an explicit length.
        if sql.contains('\0') {
            return Err("SQLite 语句包含空字符".into());
        }
        let mut batch = Batch::new(&self.conn, sql);
        let mut stmt = batch.next().map_err(sqlite_error)?.ok_or("请输入 SQL")?;
        if batch.next().map_err(sqlite_error)?.is_some() {
            return Err("请选中一条 SQL 执行".into());
        }
        let writable = !stmt.readonly();
        let first = first_keyword(sql);
        // SQLite classifies transaction control as readonly even when it
        // commits earlier writes. RELEASE can end an outermost savepoint.
        // Keep ROLLBACK and transactions with no main write lock usable.
        let commits_write = !self.conn.is_autocommit()
            && ["COMMIT", "END", "RELEASE"]
                .iter()
                .any(|word| first.eq_ignore_ascii_case(word))
            && self
                .conn
                .transaction_state(Some("main"))
                .map_err(sqlite_error)?
                == rusqlite::TransactionState::Write;
        if writable || commits_write {
            self.check_write_access()?;
        }
        if stmt.column_count() == 0 {
            return Ok(Grid {
                affected: Some(stmt.execute([]).map_err(sqlite_error)? as u64),
                ..Grid::default()
            });
        }
        if !writable || !is_dml(first) {
            return read_grid(&mut stmt);
        }
        // RETURNING mutates the table before the client decodes its rows.
        // Reprepare inside a savepoint so a decode error rolls back this
        // statement, including when the caller already has a transaction.
        drop(stmt);
        let savepoint = self.conn.savepoint().map_err(sqlite_error)?;
        let grid = read_grid(&mut savepoint.prepare(sql).map_err(sqlite_error)?)?;
        savepoint.commit().map_err(sqlite_error)?;
        Ok(grid)
    }

    fn update(&mut self, sql: &str, params: Vec<Cell>) -> Result<()> {
        self.check_write_access()?;
        // db-core binds the new value first, then every primary key in order.
        for (index, param) in params.iter().enumerate() {
            if let Some(value) = param {
                check_field_len(value.len())?;
                // Binding a displayed infinity as TEXT can match a different
                // row containing the literal string in a numeric key column.
                if index != 0
                    && (matches!(value.as_str(), "inf" | "-inf") || is_blob_summary(value))
                {
                    return Err("无法用该类型的主键定位".into());
                }
            }
        }
        let tx = self.conn.transaction().map_err(sqlite_error)?;
        let count = tx
            .execute(sql, params_from_iter(params))
            .map_err(sqlite_error)?;
        check_count(count as u64)?;
        tx.commit().map_err(sqlite_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invisible_marks_do_not_turn_memory_identifiers_into_relative_files() {
        for path in [
            "\u{feff}  :me\u{200b}mory: \u{2060}",
            "Fi\u{2060}Le::MEMORY:?cache=shared",
            "\u{feff} file:local?cache=shared&Mode=Memory",
        ] {
            assert_eq!(
                validate_path(path).unwrap_err(),
                "SQLite 不支持内存库，请提供文件路径"
            );
        }
        assert!(validate_path("本地/库\u{feff}名.db").is_ok());
    }

    #[test]
    fn rollback_if_location_is_not_unique() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Sqlite::open(dir.path().join("rollback.db").to_str().unwrap()).unwrap();
        db.conn
            .execute_batch("CREATE TABLE t(v); INSERT INTO t VALUES (1), (2)")
            .unwrap();
        assert_eq!(
            db.update("UPDATE t SET v = ?", vec![None]).unwrap_err(),
            "更新影响了 2 行，预期 1 行，请刷新后重试"
        );
        assert_eq!(
            db.query("SELECT sum(v) FROM t").unwrap().rows[0][0].as_deref(),
            Some("3")
        );
    }
}

impl transfer::Transfer for Sqlite {
    fn stream(&mut self, sql: &str, emit: &mut transfer::Emit<'_>) -> Result<()> {
        let mut stmt = self.conn.prepare(sql).map_err(sqlite_error)?;
        let width = stmt.column_count();
        let mut cursor = stmt.query([]).map_err(sqlite_error)?;
        while let Some(row) = cursor.next().map_err(sqlite_error)? {
            use db_io::SqlType::{Hex, Number, Text};
            let mut values = Vec::with_capacity(width);
            let mut types = Vec::with_capacity(width);
            for i in 0..width {
                let (cell, ty) = match row.get_ref(i).map_err(sqlite_error)? {
                    ValueRef::Null => (None, Text),
                    ValueRef::Integer(v) => (Some(v.to_string()), Number),
                    ValueRef::Real(v) if v.is_finite() => (Some(format!("{v:?}")), Number),
                    ValueRef::Real(_) => return Err("无法导出非有限数值".into()),
                    ValueRef::Text(v) => (Some(decode_text(v)?.to_owned()), Text),
                    ValueRef::Blob(v) => {
                        check_field_len(v.len())?;
                        (Some(hex::encode(v)), Hex)
                    }
                };
                values.push(cell);
                types.push(ty);
            }
            emit(values, &types)?;
        }
        Ok(())
    }

    fn ddl(&mut self, table: &Table) -> Result<transfer::Ddl> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT sql FROM main.sqlite_schema WHERE tbl_name=?1 AND type IN ('table','index')
             AND sql IS NOT NULL ORDER BY type='table' DESC",
            )
            .map_err(sqlite_error)?;
        let mut rows = stmt.query([&table.name]).map_err(sqlite_error)?;
        let create =
            catalog_text(rows.next().map_err(sqlite_error)?.ok_or("缺少建表语句")?, 0)?.to_owned();
        let mut after = Vec::new();
        while let Some(row) = rows.next().map_err(sqlite_error)? {
            after.push((1, catalog_text(row, 0)?.to_owned()));
        }
        Ok(transfer::Ddl { create, after })
    }

    fn generated(&mut self, table: &Table) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT name FROM main.pragma_table_xinfo(?1,'main') WHERE hidden<>0")
            .map_err(sqlite_error)?;
        let rows = stmt
            .query_map([&table.name], |r| r.get(0))
            .map_err(sqlite_error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(sqlite_error)
    }

    fn insert(
        &mut self,
        sql: &str,
        params: Vec<Cell>,
    ) -> std::result::Result<u64, transfer::InsertFailure> {
        use transfer::InsertFailure::*;
        self.check_write_access()?;
        self.conn
            .execute(sql, params_from_iter(params))
            .map(|n| n as u64)
            .map_err(|err| match err.sqlite_error_code() {
                Some(ErrorCode::ConstraintViolation | ErrorCode::TypeMismatch) => {
                    Row(sqlite_error(err))
                }
                _ => Fatal(sqlite_error(err)),
            })
    }
}
