use crate::{Cell, Column, Driver, Edit, Result, Structure, Table};
use std::borrow::Cow;
use std::collections::HashSet;

// The builder accepts a single name, never a path, wildcard or SQL fragment.
// Spaces inside names, non-ASCII characters and escaped delimiters are valid.
pub(crate) fn validate_identifier(name: &str) -> Result<()> {
    if name.trim().is_empty()
        || name.chars().any(char::is_control)
        || name.contains(['.', '*', ';'])
        || name.contains("--")
    {
        return Err("标识符无效，请分别提供模式名、表名或列名".into());
    }
    Ok(())
}

pub(crate) fn quote(q: char, name: &str) -> String {
    // Reserve the escaped length so even one embedded quote in a long
    // literal does not trigger a second allocation. Wrapping every piece
    // (including empty ones) doubles the delimiter at each join.
    let delimiters = name.matches(q).count() + 2;
    let mut quoted = String::with_capacity(name.len() + delimiters * q.len_utf8());
    for piece in name.split(q) {
        quoted.push(q);
        quoted.push_str(piece);
        quoted.push(q);
    }
    quoted
}

// The opening delimiter has already been consumed. SQLite's bracketed
// identifiers end at the first ']', unlike the doubled quote forms.
fn after_quote(text: &str, close: char, backslash: bool) -> Result<&str> {
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == close {
            if close == ']' || !chars.as_str().starts_with(close) {
                return Ok(chars.as_str());
            }
            chars.next();
        } else if backslash && c == '\\' {
            chars.next();
        }
    }
    Err("SQL 引号未闭合".into())
}

// In PostgreSQL, E'...' keeps its escape mode across a newline followed
// by another single-quoted part. Line comments can be in the gap, but
// block comments and Unicode line separators do not continue the string.
fn pg_continuation(mut gap: &str) -> Option<&str> {
    let mut newline = false;
    loop {
        match gap.as_bytes().first()? {
            b'\r' | b'\n' => newline = true,
            b' ' | b'\t' | b'\x0b' | b'\x0c' => {}
            b'-' if gap.starts_with("--") => {
                gap = &gap[gap.find(['\r', '\n'])?..];
                continue;
            }
            b'\'' if newline => return Some(&gap[1..]),
            _ => return None,
        }
        gap = &gap[1..];
    }
}

fn after_block_comment(mut text: &str, nested: bool) -> Result<&str> {
    let mut depth = 1usize;
    while let Some(i) = text.find(['*', '/']) {
        text = &text[i..];
        if let Some(rest) = text.strip_prefix("*/") {
            depth -= 1;
            if depth == 0 {
                return Ok(rest);
            }
            text = rest;
        } else if nested && text.starts_with("/*") {
            depth += 1;
            text = &text[2..];
        } else {
            text = &text[1..];
        }
    }
    Err("SQL 块注释未闭合".into())
}

// Within a PostgreSQL dollar tag or SQLite parameter, non-ASCII spaces
// are name characters. Never consume a control as part of an unquoted name.
fn word_start(c: char) -> bool {
    c == '_' || c.is_ascii_alphabetic() || (!c.is_ascii() && !c.is_control())
}

fn word_char(c: char) -> bool {
    word_start(c) || c.is_ascii_digit() || c == '$'
}

fn unquoted_word_char(c: char) -> bool {
    !c.is_whitespace() && word_char(c)
}

fn line_comment(driver: Driver, sql: &str) -> bool {
    let Some(tail) = sql.strip_prefix("--") else {
        return driver == Driver::Mysql && sql.starts_with('#');
    };
    // MySQL also permits subtraction followed by a unary minus (1--2).
    driver != Driver::Mysql
        || tail.is_empty()
        || tail.starts_with(|c: char| c.is_ascii_whitespace() || c.is_ascii_control())
}

// Consume underscores only when followed by a digit. PostgreSQL also
// permits one immediately after a base prefix.
fn radix_digits(text: &str, radix: u32) -> &str {
    let digit = |c: char| c.is_digit(radix);
    let mut rest = text.trim_start_matches(digit);
    while let Some(next) = rest.strip_prefix('_') {
        if !next.starts_with(digit) {
            break;
        }
        rest = next.trim_start_matches(digit);
    }
    rest
}

// Called on an ASCII digit. Otherwise the word scanner could mistake the
// tail of 1e2$1 or 0xff$tag$ for a name containing '$'. No value conversion.
fn after_pg_number(sql: &str) -> &str {
    let radix = match sql.as_bytes() {
        [b'0', b'x' | b'X', ..] => 16,
        [b'0', b'o' | b'O', ..] => 8,
        [b'0', b'b' | b'B', ..] => 2,
        _ => 10,
    };
    if radix != 10 {
        let digits = &sql[2..];
        let end = radix_digits(digits, radix);
        if end.len() < digits.len() {
            return end;
        }
    }

    let decimal = |c: char| c.is_ascii_digit();
    let mut rest = radix_digits(sql, 10);
    if let Some(frac) = rest.strip_prefix('.') {
        rest = if frac.starts_with(decimal) {
            radix_digits(frac, 10)
        } else {
            frac
        };
    }
    if let Some(exp) = rest.strip_prefix(['e', 'E']) {
        let digits = exp.strip_prefix(['+', '-']).unwrap_or(exp);
        if digits.starts_with(decimal) {
            return radix_digits(digits, 10);
        }
    }
    rest
}

// After ruling out a positional parameter, check for $$ or a case-sensitive
// $tag$. A lone dollar sign consumes only itself.
fn after_pg_dollar(sql: &str) -> Result<&str> {
    let tail = &sql[1..];
    let suffix = tail.trim_start_matches(|c: char| word_start(c) || c.is_ascii_digit());
    let Some(body) = suffix.strip_prefix('$') else {
        return Ok(tail);
    };
    let delimiter = &sql[..sql.len() - body.len()];
    body.split_once(delimiter)
        .map(|(_, rest)| rest)
        .ok_or_else(|| "SQL 美元引号未闭合".into())
}

// Keep the x in 0xFF$param out of the name scanner. SQLite needs a hex
// digit immediately after the prefix. Consume other digit runs together
// so a zero inside 10xFF cannot start a new hexadecimal literal.
fn after_sqlite_digits(sql: &str) -> &str {
    match sql.as_bytes() {
        [b'0', b'x' | b'X', first, ..] if first.is_ascii_hexdigit() => radix_digits(&sql[2..], 16),
        _ => sql.trim_start_matches(|c: char| c.is_ascii_digit()),
    }
}

// SQLite accepts Tcl-style parameter names such as $scope::key(x;?1).
// Punctuation in the optional suffix belongs to the same parameter.
fn after_sqlite_parameter(text: &str) -> Result<&str> {
    let mut tail = text.trim_start_matches(word_char);
    while let Some(rest) = tail.strip_prefix("::") {
        tail = rest.trim_start_matches(word_char);
    }
    let Some(suffix) = tail.strip_prefix('(') else {
        return Ok(tail);
    };
    // Stop at the first invalid character even if the closing ')' is far away.
    suffix
        .trim_start_matches(|c: char| c != ')' && !c.is_ascii_whitespace() && !c.is_control())
        .strip_prefix(')')
        .ok_or_else(|| "SQLite 参数后缀无效".into())
}

impl Driver {
    /// Legacy escaping API. Use Dialect::quote_identifier for checked input.
    pub fn quote(self, name: &str) -> String {
        quote(self.dialect().quote_char(), name)
    }

    /// Legacy escaping API. An empty schema leaves the name unqualified.
    /// Use Dialect::qualified for checked input.
    pub fn qualified(self, table: &Table) -> String {
        let name = self.quote(&table.name);
        if table.schema.is_empty() {
            name
        } else {
            format!("{}.{name}", self.quote(&table.schema))
        }
    }

    /// Split ordinary SQL at unquoted semicolons, borrowing trimmed slices.
    /// Retain comments on statements and discard empty or comment-only parts.
    /// Strip one initial BOM. Further BOMs before the first code token of a
    /// statement stay in the slice without becoming part of that token.
    /// SQLite also treats a BOM between tokens as whitespace.
    /// Preserve non-ASCII spaces in SQLite parameter names and PostgreSQL
    /// dollar tags, and handle newline continuations of PostgreSQL E strings.
    /// Assumes default MySQL escapes and PostgreSQL standard strings. This
    /// lexical helper does not parse procedural blocks or client directives.
    /// Rejects NUL, unquoted non-whitespace controls, unterminated quotes
    /// or block comments, a PostgreSQL parameter immediately followed by an
    /// unquoted name, invalid SQLite parameter suffixes and executable MySQL
    /// comments. No partial results are returned on error.
    ///
    /// ```
    /// use db_core::Driver;
    /// let driver = Driver::Postgres;
    /// let sql = "SELECT ';$9', $1, $1; /* empty */ ; SELECT $$;$$";
    /// let parts = driver.split_statements(sql)?;
    /// assert_eq!(parts, ["SELECT ';$9', $1, $1", "SELECT $$;$$"]);
    /// assert_eq!(driver.count_placeholders(sql)?, 2);
    /// # Ok::<(), String>(())
    /// ```
    pub fn split_statements(self, sql: &str) -> Result<Vec<&str>> {
        self.split_statements_limited(sql, usize::MAX)
    }

    /// Bound memory for a file containing many tiny statements.
    pub fn split_statements_limited(self, sql: &str, limit: usize) -> Result<Vec<&str>> {
        let mut statements = Vec::new();
        let mut exceeded = false;
        self.scan_sql(sql, |part| {
            if statements.len() < limit {
                statements.push(part);
            } else {
                exceeded = true;
            }
        })?;
        if exceeded {
            return Err(format!("SQL 脚本不能超过 {limit} 条语句"));
        }
        Ok(statements)
    }

    /// Count placeholder occurrences across the input, including repeats.
    /// MySQL uses `?`, PostgreSQL `$n`, SQLite `?`, `?n` and named parameters
    /// (`:name`, `@name`, `$name`). A MySQL `?` immediately followed by an
    /// identifier character is not a marker. PostgreSQL rejects a name
    /// starting immediately after a parameter number. Numeric literals such
    /// as `1e2` and `0xff` end before a PostgreSQL dollar quote or parameter.
    /// SQLite hex literals end before a dollar parameter. SQLite `::`
    /// separates name components and cannot introduce a parameter.
    /// Does not infer bind slots or validate indices. Uses the same rules
    /// as [Self::split_statements].
    pub fn count_placeholders(self, sql: &str) -> Result<usize> {
        self.scan_sql(sql, |_| {})
    }

    fn scan_sql<'a>(self, sql: &'a str, mut emit: impl FnMut(&'a str)) -> Result<usize> {
        if sql.contains('\0') {
            return Err("SQL 不能包含 NUL".into());
        }
        let mysql = self == Self::Mysql;
        let pg = self == Self::Postgres;
        let mut start = sql.strip_prefix('\u{feff}').unwrap_or(sql);
        let mut rest = start;
        // Only trim the trivia beyond the last token. Trimming the entire
        // slice could shorten a SQLite parameter, even leaving a bare ':'.
        let mut code_end = 0;
        let mut finish = |part: &'a str, code_end: usize| {
            if code_end != 0 {
                let end = code_end + part[code_end..].trim_end().len();
                emit(part[..end].trim_start());
            }
        };
        let mut count = 0;
        while let Some(c) = rest.chars().next() {
            let tail = &rest[c.len_utf8()..];
            match c {
                ';' => {
                    finish(&start[..start.len() - rest.len()], code_end);
                    code_end = 0;
                    start = tail;
                    rest = tail;
                }
                c if c.is_whitespace() => rest = tail,
                // A slice scanned on its own loses its initial BOM. Keep
                // the same token boundary here, especially before $ and E'.
                // SQLite recognizes a BOM at any token boundary. Inside a
                // name it has already been consumed by the name scanner.
                '\u{feff}' if code_end == 0 || self == Self::Sqlite => rest = tail,
                c if c.is_control() => return Err("SQL 包含无效控制字符".into()),
                '/' if tail.starts_with('*') => {
                    if mysql && (tail.starts_with("*!") || tail.starts_with("*M!")) {
                        return Err("不支持 MySQL 可执行注释".into());
                    }
                    rest = after_block_comment(&tail[1..], pg)?;
                }
                '-' | '#' if line_comment(self, rest) => {
                    let end = tail.find(|ch| ch == '\n' || (pg && ch == '\r'));
                    rest = &tail[end.unwrap_or(tail.len())..];
                }
                _ => {
                    rest = match c {
                        '\'' | '"' => after_quote(tail, c, mysql)?,
                        '`' if !pg => after_quote(tail, c, false)?,
                        '[' if self == Self::Sqlite => after_quote(tail, ']', false)?,
                        'e' | 'E' if pg && tail.starts_with('\'') => {
                            let mut end = after_quote(&tail[1..], '\'', true)?;
                            while let Some(next) = pg_continuation(end) {
                                end = after_quote(next, '\'', true)?;
                            }
                            end
                        }
                        '0'..='9' if pg => after_pg_number(rest),
                        '0'..='9' if self == Self::Sqlite => after_sqlite_digits(rest),
                        '$' if pg && tail.starts_with(|c: char| c.is_ascii_digit()) => {
                            let end = tail.trim_start_matches(|c: char| c.is_ascii_digit());
                            // PostgreSQL's param_junk rule uses the start of
                            // an identifier. '$' can still start another token.
                            if end.starts_with(|c: char| !c.is_whitespace() && word_start(c)) {
                                return Err("PostgreSQL 参数编号后不能紧接标识符".into());
                            }
                            count += 1;
                            end
                        }
                        '$' if pg => after_pg_dollar(rest)?,
                        '?' if mysql => {
                            // MySQL's prepared-statement lexer checks the
                            // next character, including digits and '$'.
                            if !tail.starts_with(unquoted_word_char) {
                                count += 1;
                            }
                            tail
                        }
                        '?' if self == Self::Sqlite => {
                            count += 1;
                            // As with PostgreSQL $n, never parse the index.
                            tail.trim_start_matches(|c: char| c.is_ascii_digit())
                        }
                        // A bare :: cannot turn its second ':' into a marker.
                        // An odd run still leaves one ':' to introduce a name.
                        ':' if self == Self::Sqlite && tail.starts_with(':') => {
                            rest.trim_start_matches("::")
                        }
                        ':' | '@' | '$' if self == Self::Sqlite => {
                            // Tcl-style names can start in the root namespace.
                            let name = tail.trim_start_matches("::");
                            if name.starts_with(word_char) {
                                count += 1;
                                after_sqlite_parameter(name)?
                            } else {
                                name
                            }
                        }
                        // Consume whole unquoted names so e.g. 表$1 and nameE
                        // cannot introduce a parameter or an escape string.
                        c if word_start(c) => tail.trim_start_matches(unquoted_word_char),
                        _ => tail,
                    };
                    code_end = start.len() - rest.len();
                }
            }
        }
        finish(start, code_end);
        Ok(count)
    }

    fn parameter(self, position: usize) -> String {
        if self == Driver::Postgres {
            format!("${}", position)
        } else {
            "?".to_owned()
        }
    }

    /// One-based pages of 1–500 rows. Without a primary key the order is unspecified.
    pub fn page_sql(
        self,
        table: &Table,
        structure: &Structure,
        page: u32,
        size: u32,
    ) -> Result<String> {
        self.dialect().page_sql(table, structure, page, size)
    }

    fn update_column<'a>(self, structure: &'a Structure, name: &str) -> Result<&'a Column> {
        // A Structure can preserve duplicate labels. Picking the first match
        // could hide a read-only column or bind the same key twice.
        let mut seen = HashSet::with_capacity(structure.columns.len());
        let mut target = None;
        for column in &structure.columns {
            // Match DDL collision rules, but require the original spelling for edits.
            let identity = match self {
                Self::Mysql => Cow::Owned(column.name.to_lowercase()),
                Self::Sqlite => Cow::Owned(column.name.to_ascii_lowercase()),
                Self::Postgres => Cow::Borrowed(column.name.as_str()),
                Self::Redis | Self::Mongodb => Cow::Borrowed(column.name.as_str()),
            };
            if !seen.insert(identity) {
                return Err("表结构包含重复列名，无法编辑".into());
            }
            if column.name == name {
                target = Some(column);
            }
        }
        target.ok_or_else(|| "列不存在".into())
    }

    /// Pass a fresh server-side schema. The first parameter is the new cell
    /// (including NULL), followed by all key values in primary-key order.
    /// This uses the supplied schema verbatim. For SQLite pass "main" to
    /// target the same table as an unqualified browse even if temp shadows it.
    pub fn update_sql(
        self,
        table: &Table,
        structure: &Structure,
        edit: &Edit,
    ) -> Result<(String, Vec<Cell>)> {
        let dialect = self.dialect();
        let column = self.update_column(structure, &edit.column)?;
        if table.view || column.pk != 0 || column.read_only {
            return Err("视图、主键、生成列或二进制列不可编辑".into());
        }
        if edit.value.is_none() && !column.nullable {
            return Err("该列不能设为 NULL".into());
        }
        let keys = structure.keys();
        if keys.is_empty() || keys.len() != edit.keys.len() {
            return Err("需要完整的主键才能编辑".into());
        }
        let target = dialect.qualified(table)?;
        let column = dialect.quote_identifier(&column.name)?;
        // Keep even large cell values borrowed until the whole edit is valid.
        let mut values = Vec::with_capacity(keys.len() + 1);
        values.push(edit.value.as_ref());
        let mut conditions = Vec::with_capacity(keys.len());
        for (index, key) in keys.into_iter().enumerate() {
            if key.pk != index + 1 {
                return Err("主键序号必须从 1 开始连续且不重复".into());
            }
            if key.read_only {
                return Err("无法用该类型的主键定位".into());
            }
            let value = edit.keys.get(&key.name).ok_or("缺少主键值")?;
            values.push(Some(value));
            conditions.push(format!(
                "{} = {}",
                dialect.quote_identifier(&key.name)?,
                self.parameter(values.len())
            ));
        }
        Ok((
            format!(
                "UPDATE {target} SET {column} = {} WHERE {}",
                self.parameter(1),
                conditions.join(" AND ")
            ),
            values.into_iter().map(|value| value.cloned()).collect(),
        ))
    }
}

impl Structure {
    /// Return known key columns in ordinal order without changing the grid's
    /// column order. Updates additionally require a complete, unambiguous key.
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
