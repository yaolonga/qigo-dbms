//! A small allowlist, not a full SQL parser. Reject dialect-dependent forms
//! we cannot unambiguously scan. The driver must also enforce DB permissions.
use db_core::Driver;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Denial {
    Unsupported,
    MultipleStatements,
    Destructive,
    MissingWhere,
    ReadOnly,
}

use Denial::*;

/// Consume one quoted value or identifier, including SQL's doubled delimiters.
/// Backslash escaping depends on server settings, so never guess its meaning.
fn quoted(bytes: &[u8], mut i: usize) -> Result<usize, Denial> {
    let delimiter = if bytes[i] == b'[' { b']' } else { bytes[i] };
    i += 1;
    while i < bytes.len() {
        let byte = bytes[i];
        i += 1;
        if byte == b'\\' {
            return Err(Unsupported);
        }
        if byte == delimiter {
            if delimiter != b']' && bytes.get(i) == Some(&delimiter) {
                i += 1;
            } else {
                return Ok(i);
            }
        }
    }
    Err(Unsupported)
}

fn block_comment(bytes: &[u8]) -> Result<usize, Denial> {
    // MySQL, MariaDB and TiDB executable comments, optimizer hints and
    // nested comments cannot safely be discarded across dialects.
    if bytes.starts_with(b"/*!")
        || bytes.starts_with(b"/*M!")
        || bytes.starts_with(b"/*T!")
        || bytes.starts_with(b"/*+")
    {
        return Err(Unsupported);
    }
    for (i, pair) in bytes[2..].windows(2).enumerate() {
        match pair {
            b"/*" => return Err(Unsupported),
            b"*/" => return Ok(i + 4),
            _ => {}
        }
    }
    Err(Unsupported)
}

fn word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || !byte.is_ascii()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Token<'a> {
    Word(&'a str),
    Quoted(&'a str),
    // Length in tokens, including both parentheses. This lets policy checks
    // skip a whole group without recursion or rescanning its contents.
    Open(usize),
    Symbol(u8),
}

use Token::*;

fn blocked_function(word: &str) -> bool {
    matches!(
        word,
        "LOAD_EXTENSION" | "WRITEFILE" | "LOAD_FILE" | "NEXTVAL" | "SETVAL"
        | "PG_ADVISORY_LOCK" | "PG_NOTIFY" | "PG_TERMINATE_BACKEND" | "DBLINK_EXEC"
    )
}

/// Keep comments as token boundaries. Only a single final semicolon is optional.
fn tokenize(upper: &str, driver: Driver) -> Result<Vec<Token<'_>>, Denial> {
    let bytes = upper.as_bytes();
    let mut tokens = Vec::new();
    let mut opens = Vec::new();
    let mut i = 0;
    let mut ended = false;

    while i < bytes.len() {
        let rest = &bytes[i..];
        let byte = rest[0];
        if byte.is_ascii_whitespace() || byte == b'\x0b' {
            i += 1;
            continue;
        }
        if rest.starts_with(b"/*") {
            i += block_comment(rest)?;
            continue;
        }
        if rest.starts_with(b"--") || (byte == b'#' && driver == Driver::Mysql) {
            if driver == Driver::Mysql
                && byte == b'-'
                && !rest.get(2).is_some_and(u8::is_ascii_whitespace)
            {
                return Err(Unsupported);
            }
            i += rest
                .iter()
                .position(|&b| b == b'\n' || (driver == Driver::Postgres && b == b'\r'))
                .unwrap_or(rest.len());
            continue;
        }
        if ended {
            return Err(MultipleStatements);
        }
        if byte == b';' {
            if !opens.is_empty() || tokens.is_empty() {
                return Err(Unsupported);
            }
            ended = true;
            i += 1;
            continue;
        }
        if word_byte(byte) {
            let start = i;
            while i < bytes.len() && word_byte(bytes[i]) {
                i += 1;
            }
            let word = &upper[start..i];
            // Non-ASCII identifiers are valid. Do not guess whether a server
            // treats a non-ASCII space within one as a keyword separator.
            if !word.is_ascii() && word.chars().any(char::is_whitespace) {
                return Err(Unsupported);
            }
            tokens.push(Word(word));
            continue;
        }
        match byte {
            b'\'' | b'"' | b'`' | b'[' => {
                if (byte == b'`' && driver == Driver::Postgres)
                    || (byte == b'[' && driver != Driver::Sqlite)
                {
                    return Err(Unsupported);
                }
                let end = quoted(bytes, i)?;
                tokens.push(Quoted(&upper[i + 1..end - 1]));
                i = end;
            }
            b'(' => {
                opens.push(tokens.len());
                tokens.push(Open(0));
                i += 1;
            }
            b')' => {
                let start = opens.pop().ok_or(Unsupported)?;
                tokens.push(Symbol(byte));
                tokens[start] = Open(tokens.len() - start);
                i += 1;
            }
            b':' if driver == Driver::Postgres && rest.starts_with(b"::") => {
                tokens.push(Symbol(byte));
                i += 2;
            }
            b'.' | b',' | b'=' | b'+' | b'-' | b'*' | b'/' | b'%' | b'<' | b'>'
            | b'!' | b'|' | b'&' | b'~' | b'^' => {
                tokens.push(Symbol(byte));
                i += 1;
            }
            // No bind markers, dollar quotes, backslashes or unknown delimiters.
            _ => return Err(Unsupported),
        }
    }

    if !opens.is_empty() {
        return Err(Unsupported);
    }
    Ok(tokens)
}

/// Only remove parentheses whose matching close ends the entire expression.
fn unwrapped<'a>(mut tokens: &'a [Token<'a>]) -> &'a [Token<'a>] {
    while matches!(tokens.first(), Some(Open(n)) if *n == tokens.len()) {
        tokens = &tokens[1..tokens.len() - 1];
    }
    tokens
}

/// Require a read query at each CTE boundary. A SELECT somewhere after WITH
/// could instead be the source of a write. Nested groups are checked separately.
fn check_with(mut tail: &[Token<'_>]) -> Result<(), Denial> {
    tail = tail.strip_prefix(&[Word("RECURSIVE")]).unwrap_or(tail);
    loop {
        let [Word(_) | Quoted(_), rest @ ..] = tail else {
            return Err(Unsupported);
        };
        // Optional column list after the CTE name.
        tail = match rest {
            [Open(n), ..] => &rest[*n..],
            _ => rest,
        };
        tail = tail.strip_prefix(&[Word("AS")]).ok_or(Unsupported)?;
        tail = match tail {
            [Word("NOT"), Word("MATERIALIZED"), rest @ ..]
            | [Word("MATERIALIZED"), rest @ ..] => rest,
            _ => tail,
        };
        let [Open(n), ..] = tail else {
            return Err(Unsupported);
        };
        let query = unwrapped(&tail[1..n - 1]);
        if !matches!(query.first(), Some(Word("SELECT" | "VALUES" | "WITH"))) {
            return Err(Unsupported);
        }
        tail = &tail[*n..];
        if let [Symbol(b','), rest @ ..] = tail {
            tail = rest;
        } else {
            return match unwrapped(tail).first() {
                Some(Word("SELECT")) => Ok(()),
                _ => Err(Unsupported),
            };
        }
    }
}

/// INTO can only introduce the INSERT target, never a SELECT destination.
fn insert_prefix(prefix: &[Token<'_>]) -> bool {
    matches!(
        prefix,
        [] | [Word("IGNORE" | "LOW_PRIORITY" | "DELAYED" | "HIGH_PRIORITY")]
            | [Word("LOW_PRIORITY" | "DELAYED" | "HIGH_PRIORITY"), Word("IGNORE")]
            | [Word("OR"), Word("ABORT" | "FAIL" | "IGNORE" | "ROLLBACK")]
    )
}

/// Scan every level, including subqueries, even when the outer command can write.
fn check_body(command: &str, body: &[Token<'_>]) -> Result<(), Denial> {
    let mut awaiting_source = command == "INSERT";
    for (i, token) in body.iter().enumerate() {
        match token {
            Word("DROP" | "TRUNCATE") => return Err(Destructive),
            Word(
                "CREATE" | "ALTER" | "RENAME" | "GRANT" | "REVOKE" | "INSERT" | "UPDATE"
                | "DELETE" | "MERGE" | "LOCK" | "FOR" | "OUTFILE" | "DUMPFILE",
            ) => return Err(Unsupported),
            Word("INTO") if command != "INSERT" || !insert_prefix(&body[..i]) => {
                return Err(Unsupported);
            }
            // INSERT INTO target WITH ... SELECT is also a CTE boundary.
            // Later WITHs can be part of expressions such as WITH TIME ZONE.
            Word("WITH") if awaiting_source => {
                check_with(&body[i + 1..])?;
                awaiting_source = false;
            }
            Word("SELECT" | "VALUES" | "SET") => awaiting_source = false,
            // REPLACE(...) is also a scalar string function.
            Word("REPLACE") if !matches!(body.get(i + 1), Some(Open(_))) => {
                return Err(Unsupported);
            }
            Word(name) if blocked_function(name) => return Err(Unsupported),
            Quoted(name) if blocked_function(name) && matches!(body.get(i + 1), Some(Open(_))) => {
                return Err(Unsupported);
            }
            Open(n) => {
                if let [Word("WITH"), tail @ ..] = &body[i + 1..i + n - 1] {
                    check_with(tail)?;
                    awaiting_source = false;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Only a nonempty outer predicate counts. Ignore qualified names and whole
/// subqueries, and stop at clauses that follow the filter.
fn has_filter(body: &[Token<'_>]) -> bool {
    let mut i = 0;
    let mut after_where = false;
    while i < body.len() {
        match body[i] {
            Open(n) if !after_where => {
                i += n;
                continue;
            }
            Word(_) if i > 0 && body[i - 1] == Symbol(b'.') => {}
            Word("RETURNING" | "ORDER" | "LIMIT") => return false,
            Word("WHERE" | "AND" | "OR") if after_where => return false,
            Word("WHERE") => after_where = true,
            Open(_) | Word("NOT") | Symbol(b'+' | b'-' | b'!' | b'~') => {}
            Word(_) | Quoted(_) if after_where => return true,
            _ if after_where => return false,
            _ => {}
        }
        i += 1;
    }
    false
}

pub(crate) fn check(sql: &str, driver: Driver, read_only: bool) -> Result<(), Denial> {
    if sql.contains(['\0', '\u{feff}']) {
        return Err(Unsupported);
    }
    let upper = sql.to_ascii_uppercase();
    let tokens = tokenize(&upper, driver)?;
    let statement = unwrapped(&tokens);
    let [Word(command), body @ ..] = statement else {
        return Err(Unsupported);
    };
    match *command {
        "DROP" | "TRUNCATE" => return Err(Destructive),
        "SELECT" | "WITH" => {}
        "INSERT" | "UPDATE" | "DELETE" if read_only => return Err(ReadOnly),
        "INSERT" | "UPDATE" | "DELETE" => {}
        _ => return Err(Unsupported),
    }
    check_body(command, body)?;
    match *command {
        "WITH" => check_with(body),
        "UPDATE" | "DELETE" if !has_filter(body) => Err(MissingWhere),
        // Keep the write allowlist limited to direct statements.
        "INSERT" | "UPDATE" | "DELETE" if statement.len() != tokens.len() => Err(Unsupported),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Driver::*;

    const DRIVERS: [Driver; 3] = [Mysql, Postgres, Sqlite];

    #[test]
    fn destructive_ddl_is_never_allowed() {
        for driver in DRIVERS {
            for sql in ["DrOp table t", "/* ok */ TrUnCaTe t", "-- x\nDROP DATABASE test"] {
                for read_only in [false, true] {
                    assert_eq!(check(sql, driver, read_only), Err(Destructive), "{sql}");
                }
            }
        }
    }

    #[test]
    fn unfiltered_delete_and_update_are_rejected_even_with_decoys() {
        for sql in [
            "delete from t", "DELETE FROM t LIMIT 1", "UPDATE t SET x=1",
            "update t set x='where id = 1'", "delete from t /* where */",
            "delete from t -- where id=1", "update t set x=1 where /* empty */;",
            "UPDATE t SET x=(SELECT x FROM a WHERE id=2)",
            "delete from t returning (select 1 where true)",
            "UPDATE t SET somewhere=1", "UPDATE t SET 中文where=1",
            "UPDATE t SET \"WHERE\"=1",
        ] {
            for driver in DRIVERS {
                assert_eq!(check(sql, driver, false), Err(MissingWhere), "{sql}");
            }
        }
        for sql in ["UPDATE t SET [where]=1", "UPDATE t SET `where`=1"] {
            assert_eq!(check(sql, Sqlite, false), Err(MissingWhere));
        }
        assert_eq!(check("DELETE FROM t # where", Mysql, false), Err(MissingWhere));
    }

    #[test]
    fn qualified_fields_and_returning_aliases_are_not_filters() {
        for sql in [
            "UPDATE t SET t.where=2",
            "UPDATE t SET x=t. /*field*/ where + 1",
            "DELETE FROM db.where LIMIT 2",
            "DELETE FROM t RETURNING x AS where, y",
        ] {
            for driver in DRIVERS {
                assert_eq!(check(sql, driver, false), Err(MissingWhere), "{sql}");
            }
        }
        assert_eq!(check("UPDATE t SET t.where=2 WHERE t.id=1", Mysql, false), Ok(()));
    }

    #[test]
    fn quoted_side_effecting_functions_are_blocked_but_literals_are_safe() {
        assert!(check(r#"SELECT "nextval" /*f*/ ('x')"#, Postgres, true).is_err());
        assert!(check("SELECT [load_extension]('x')", Sqlite, true).is_err());
        assert!(check("SELECT `load_file`('x')", Mysql, true).is_err());
        assert_eq!(check("SELECT 'load_file'", Mysql, true), Ok(()));
    }

    #[test]
    fn single_filtered_writes_require_read_write_access() {
        for sql in [
            "uPdaTe t set x=2 wHeRe(id=1); -- done",
            "delete from t/**/where x='a;''b'",
            "INSERT INTO t(x) VALUES (1)",
        ] {
            for driver in DRIVERS {
                assert_eq!(check(sql, driver, true), Err(ReadOnly));
                assert_eq!(check(sql, driver, false), Ok(()), "{sql}");
            }
        }
    }

    #[test]
    fn multiple_statements_and_empty_trailing_statements_are_denied() {
        for sql in [
            "SELECT 1; DROP TABLE t", "SELECT ';';/**/SELECT 2", "SELECT 1;;",
            "SELECT 1; -- done\n DELETE FROM t WHERE id=2",
            "UPDATE t SET x=2 WHERE x=1; SELECT 2",
        ] {
            for driver in DRIVERS {
                assert_eq!(check(sql, driver, false), Err(MultipleStatements), "{sql}");
            }
        }
    }

    #[test]
    fn literals_comments_and_read_only_ctes_are_not_commands() {
        for sql in [
            "SELECT 'DROP; -- x', 'it''s fine', \"TRUNCATE\"; /* ; */",
            "/* delete */ select 1 -- ; drop\n;",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "select (select 1 where 1=1) as 中文",
        ] {
            for driver in DRIVERS {
                assert_eq!(check(sql, driver, true), Ok(()), "{sql}");
            }
        }
        assert_eq!(check("select 1::text", Postgres, true), Ok(()));
        assert_eq!(check("select `a;b` from t # ;", Mysql, true), Ok(()));
        assert_eq!(check("select [x;y] from t", Sqlite, true), Ok(()));
    }

    #[test]
    fn unsupported_writes_locks_and_ambiguous_input_fail_closed() {
        for sql in [
            "", ";", "-- empty", "select 1 /*", "select 'x", "select (1", "select 1)",
            "select 1\0", "select '\\'", "select ?1", "select $tag$x$tag$",
            "SELECT 1 /*! SQL */", "/*M! x */ SELECT 2", "/* outer /* nested */ */ SELECT 1",
            "WITH x AS (DELETE FROM t RETURNING *) SELECT * FROM x",
            "WITH x AS (SELECT 1) UPDATE t SET v=1 WHERE v=2",
            "SELECT * INTO t FROM u", "SELECT * FROM t FOR UPDATE",
            "SELECT * FROM t FOR SHARE", "SELECT * FROM t LOCK IN SHARE MODE",
            "SELECT load_extension('x')", "select nextval('x')", "SELECT 1 INTO OUTFILE 'x'",
            "ATTACH DATABASE 'x' AS y", "CALL p()", "EXPLAIN ANALYZE DELETE FROM t",
            "REPLACE INTO t VALUES (1)", "PRAGMA journal_mode", "BEGIN", "CREATE TABLE t(x int)",
            "UPDATE t SET x=:where",
        ] {
            for driver in DRIVERS {
                for read_only in [true, false] {
                    assert!(check(sql, driver, read_only).is_err(), "{sql}");
                }
            }
        }
    }

    #[test]
    fn dialect_specific_delimiters_are_not_interchangeable() {
        assert_eq!(check("SELECT 1--x; SELECT 2", Mysql, true), Err(Unsupported));
        assert_eq!(check("SELECT 1--x; SELECT 2", Postgres, true), Ok(()));
        assert_eq!(check("SELECT 1-- ok\r; SELECT 2", Postgres, true), Err(MultipleStatements));
        assert!(check("SELECT `x;y`", Postgres, true).is_err());
        assert!(check("select 1 # ; select 2", Sqlite, true).is_err());
    }
}
