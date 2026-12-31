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

// Keep the same budget as tools::parse_request even for internal callers.
// The tool layer owns the public invalid_params / too_long response.
const MAX_SQL_BYTES: usize = 64 * 1024;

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

fn line_comment(text: &str, driver: Driver) -> Result<usize, Denial> {
    if driver == Driver::Mysql
        && text.starts_with("--")
        && !text.as_bytes().get(2).is_some_and(u8::is_ascii_whitespace)
    {
        return Err(Unsupported);
    }
    for (i, ch) in text.char_indices() {
        match ch {
            '\n' => return Ok(i),
            '\r' if driver == Driver::Postgres => return Ok(i),
            // Do not silently discard the rest of a visually separate line.
            '\u{85}' | '\u{2028}' | '\u{2029}' => return Err(Unsupported),
            _ => {}
        }
    }
    Ok(text.len())
}

fn word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || !byte.is_ascii()
}

// Reject ambiguous separators and invisible formatting in unquoted words.
// Never strip or normalize them into a different identifier or keyword.
fn ambiguous_char(ch: char) -> bool {
    ch.is_whitespace() || ch.is_control() || matches!(
        ch,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Token<'a> {
    Word(&'a str),
    // Preserve both delimiters and case for literal comparisons.
    Quoted(&'a str),
    // Length in tokens, including both parentheses. This lets policy checks
    // skip a whole group without recursion or rescanning its contents.
    Open(usize),
    Symbol(u8),
    MysqlOr,
}

use Token::*;

fn blocked_function(name: Token<'_>, has_arguments: bool) -> bool {
    let folded;
    let word = match name {
        Word(word) => word,
        Quoted(raw) => {
            folded = raw[1..raw.len() - 1].to_ascii_uppercase();
            folded.as_str()
        }
        _ => return false,
    };
    // MySQL reads the current ID with (), but changes it with an argument.
    if word == "LAST_INSERT_ID" {
        return has_arguments;
    }
    matches!(
        word,
        // Extensions, file access and large object transfers.
        "LOAD_EXTENSION" | "EVAL" | "SYS_EVAL" | "SYS_EXEC" | "FTS3_TOKENIZER"
        | "READFILE" | "WRITEFILE" | "LOAD_FILE" | "FSDIR" | "EDIT"
        | "PG_READ_FILE" | "PG_READ_BINARY_FILE" | "PG_LS_DIR" | "PG_STAT_FILE"
        | "PG_LS_LOGDIR" | "PG_LS_WALDIR" | "PG_LS_TMPDIR" | "PG_LS_ARCHIVE_STATUSDIR"
        | "PG_LS_LOGICALMAPDIR" | "PG_LS_LOGICALSNAPDIR" | "PG_LS_REPLSLOTDIR"
        | "PG_FILE_WRITE" | "PG_FILE_RENAME" | "PG_FILE_UNLINK" | "PG_FILE_SYNC"
        | "LO_IMPORT" | "LO_EXPORT" | "LO_CREATE" | "LO_CREAT" | "LO_FROM_BYTEA"
        | "LO_GET" | "LO_OPEN" | "LO_CLOSE" | "LOREAD" | "LO_LSEEK" | "LO_LSEEK64"
        | "LO_PUT" | "LO_UNLINK" | "LOWRITE" | "LO_TRUNCATE" | "LO_TRUNCATE64"
        // Explicit delays and session or transaction locks.
        | "SLEEP" | "BENCHMARK" | "PG_SLEEP" | "PG_SLEEP_FOR" | "PG_SLEEP_UNTIL"
        | "MASTER_POS_WAIT" | "SOURCE_POS_WAIT" | "WAIT_FOR_EXECUTED_GTID_SET"
        | "WAIT_UNTIL_SQL_THREAD_AFTER_GTIDS"
        | "GET_LOCK" | "RELEASE_LOCK" | "RELEASE_ALL_LOCKS"
        | "SERVICE_GET_READ_LOCKS" | "SERVICE_GET_WRITE_LOCKS" | "SERVICE_RELEASE_LOCKS"
        | "VERSION_TOKENS_LOCK_SHARED" | "VERSION_TOKENS_LOCK_EXCLUSIVE" | "VERSION_TOKENS_UNLOCK"
        | "VERSION_TOKENS_SET" | "VERSION_TOKENS_EDIT" | "VERSION_TOKENS_DELETE"
        | "PG_ADVISORY_LOCK" | "PG_ADVISORY_LOCK_SHARED"
        | "PG_TRY_ADVISORY_LOCK" | "PG_TRY_ADVISORY_LOCK_SHARED"
        | "PG_ADVISORY_XACT_LOCK" | "PG_ADVISORY_XACT_LOCK_SHARED"
        | "PG_TRY_ADVISORY_XACT_LOCK" | "PG_TRY_ADVISORY_XACT_LOCK_SHARED"
        | "PG_ADVISORY_UNLOCK" | "PG_ADVISORY_UNLOCK_SHARED" | "PG_ADVISORY_UNLOCK_ALL"
        // Sequence, configuration, process and remote session changes.
        | "NEXTVAL" | "SETVAL" | "SET_CONFIG" | "PG_NOTIFY" | "PG_CANCEL_BACKEND"
        | "PG_TERMINATE_BACKEND" | "PG_RELOAD_CONF" | "DBLINK" | "DBLINK_EXEC"
        | "DBLINK_CONNECT" | "DBLINK_CONNECT_U" | "DBLINK_DISCONNECT" | "DBLINK_SEND_QUERY"
        | "DBLINK_GET_RESULT" | "DBLINK_GET_NOTIFY"
        | "DBLINK_OPEN" | "DBLINK_FETCH" | "DBLINK_CLOSE" | "DBLINK_CANCEL_QUERY"
        // These XML helpers execute SQL supplied as text.
        | "QUERY_TO_XML" | "QUERY_TO_XMLSCHEMA" | "QUERY_TO_XML_AND_XMLSCHEMA"
        // Statistics resets and backend diagnostics written to the server log.
        | "PG_STAT_RESET" | "PG_STAT_RESET_SHARED" | "PG_STAT_RESET_SINGLE_TABLE_COUNTERS"
        | "PG_STAT_RESET_SINGLE_FUNCTION_COUNTERS" | "PG_STAT_RESET_SLRU"
        | "PG_STAT_RESET_REPLICATION_SLOT" | "PG_STAT_RESET_SUBSCRIPTION"
        | "PG_STAT_STATEMENTS_RESET" | "PG_LOG_BACKEND_MEMORY_CONTEXTS"
        // Catalog changes, server logs, backups, WAL and replication state.
        | "PG_IMPORT_SYSTEM_COLLATIONS" | "PG_LOG_STANDBY_SNAPSHOT"
        | "PG_ROTATE_LOGFILE" | "PG_LOGICAL_EMIT_MESSAGE" | "PG_CREATE_RESTORE_POINT"
        | "PG_SWITCH_WAL" | "PG_SWITCH_XLOG" | "PG_WAL_REPLAY_PAUSE" | "PG_WAL_REPLAY_RESUME"
        | "PG_PROMOTE" | "PG_BACKUP_START" | "PG_BACKUP_STOP" | "PG_START_BACKUP" | "PG_STOP_BACKUP"
        | "PG_CREATE_PHYSICAL_REPLICATION_SLOT" | "PG_CREATE_LOGICAL_REPLICATION_SLOT"
        | "PG_COPY_PHYSICAL_REPLICATION_SLOT" | "PG_COPY_LOGICAL_REPLICATION_SLOT"
        | "PG_REPLICATION_SLOT_ADVANCE" | "PG_DROP_REPLICATION_SLOT"
        | "PG_LOGICAL_SLOT_GET_CHANGES" | "PG_LOGICAL_SLOT_GET_BINARY_CHANGES"
        | "PG_LOGICAL_SLOT_PEEK_CHANGES" | "PG_LOGICAL_SLOT_PEEK_BINARY_CHANGES"
        | "PG_REPLICATION_ORIGIN_CREATE" | "PG_REPLICATION_ORIGIN_DROP"
        | "PG_REPLICATION_ORIGIN_ADVANCE" | "PG_REPLICATION_ORIGIN_SESSION_SETUP"
        | "PG_REPLICATION_ORIGIN_SESSION_RESET" | "PG_REPLICATION_ORIGIN_XACT_SETUP"
        | "PG_REPLICATION_ORIGIN_XACT_RESET" | "PG_SYNC_REPLICATION_SLOTS"
    )
}

/// Keep comments as token boundaries. Only a single final semicolon is optional.
fn tokenize<'a>(sql: &'a str, upper: &'a str, driver: Driver) -> Result<Vec<Token<'a>>, Denial> {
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
            i += line_comment(&upper[i..], driver)?;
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
            if !word.is_ascii() && word.chars().any(ambiguous_char) {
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
                tokens.push(Quoted(&sql[i..end]));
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
            // Treat MySQL's default || as OR even if the server might use
            // PIPES_AS_CONCAT. Never join pipes separated by comments.
            b'|' if driver == Driver::Mysql && rest.starts_with(b"||") => {
                tokens.push(MysqlOr);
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
        // An optional column list must contain exactly one name per item.
        tail = rest;
        if let [Open(n), ..] = rest {
            let mut columns = rest[1..n - 1].split(|t| *t == Symbol(b','));
            if !columns.all(|column| matches!(column, [Word(_) | Quoted(_)])) {
                return Err(Unsupported);
            }
            tail = &rest[*n..];
        }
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
        match query {
            [Word("VALUES"), rows @ ..] => check_values(rows)?,
            [Word("SELECT" | "WITH"), _, ..] => {}
            _ => return Err(Unsupported),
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

/// ALL or DISTINCT alone cannot supply a projection or a set operand.
fn query_operand<'a>(tail: &'a [Token<'a>]) -> Result<&'a [Token<'a>], Denial> {
    let tail = match tail {
        [Word("ALL" | "DISTINCT"), rest @ ..] => rest,
        _ => tail,
    };
    match tail {
        [] | [Symbol(b')') | Word("UNION" | "INTERSECT" | "EXCEPT"), ..] => Err(Unsupported),
        [Open(n), ..] if unwrapped(&tail[..*n]).is_empty() => Err(Unsupported),
        _ => Ok(tail),
    }
}

/// A VALUES query has nonempty rows. This is separate from an INSERT's
/// default row, which some drivers spell VALUES ().
fn check_values(mut rows: &[Token<'_>]) -> Result<(), Denial> {
    loop {
        rows = rows.strip_prefix(&[Word("ROW")]).unwrap_or(rows);
        let [Open(n), ..] = rows else {
            return Err(Unsupported);
        };
        if unwrapped(&rows[..*n]).is_empty() {
            return Err(Unsupported);
        }
        rows = &rows[*n..];
        if let [Symbol(b','), rest @ ..] = rows {
            rows = rest;
        } else if matches!(rows, [Word("VALUES"), ..]) {
            return Err(Unsupported);
        } else {
            return check_group_tail(rows);
        }
    }
}

/// Recognize a CTE header without treating WITH TIME ZONE, WITH TIES or
/// WITH ORDINALITY as the start of another query.
fn cte_header(tail: &[Token<'_>]) -> bool {
    let tail = tail.strip_prefix(&[Word("RECURSIVE")]).unwrap_or(tail);
    let [Word(_) | Quoted(_), rest @ ..] = tail else {
        return false;
    };
    let rest = if let [Open(n), ..] = rest { &rest[*n..] } else { rest };
    matches!(rest,
        [Word("AS"), Open(_), ..]
        | [Word("AS"), Word("MATERIALIZED"), Open(_), ..]
        | [Word("AS"), Word("NOT"), Word("MATERIALIZED"), Open(_), ..]
    )
}

fn query_head(tokens: &[Token<'_>]) -> bool {
    match tokens {
        [Word("SELECT"), ..]
        | [Word("TABLE"), Word(_) | Quoted(_), ..]
        | [Word("VALUES"), Open(_), ..]
        | [Word("VALUES"), Word("ROW"), Open(_), ..] => true,
        [Word("WITH"), tail @ ..] => cte_header(tail),
        _ => false,
    }
}

/// A literal or a closed group cannot introduce a scalar subquery. A quoted
/// function name can take a grouped argument, e.g. "f"((SELECT 1)).
fn adjacent_query(prefix: &[Token<'_>], group: &[Token<'_>]) -> bool {
    if matches!(prefix, [.., Word("AS"), Word(_) | Quoted(_)]) {
        return query_head(unwrapped(group));
    }
    let query = match prefix.last() {
        Some(Symbol(b')')) => unwrapped(group),
        Some(Word("TRUE" | "FALSE" | "NULL"))
            if !matches!(prefix, [.., Symbol(b'.'), _]) => unwrapped(group),
        Some(Word(s)) if s.bytes().all(|b| b.is_ascii_digit()) => unwrapped(group),
        Some(Quoted(_)) => group,
        _ => return false,
    };
    query_head(query)
}

/// Stop at the next set operator in a query. A standalone write has no
/// set operands. Skip nested queries and qualified names in either case.
fn check_query_tail(tail: &[Token<'_>], allow_set: bool) -> Result<(), Denial> {
    for (i, token) in outer_tokens(tail) {
        match token {
            Word("UNION" | "INTERSECT" | "EXCEPT") if allow_set => break,
            Word("UNION" | "INTERSECT" | "EXCEPT") => return Err(Unsupported),
            // Leave AS aliases and destructive DDL to their existing checks.
            Word("TABLE") if matches!(&tail[..i], [.., Word("AS" | "DROP" | "TRUNCATE")]) => {}
            Word(_) if query_head(&tail[i..]) => return Err(Unsupported),
            Open(n) if adjacent_query(&tail[..i], &tail[i + 1..i + n - 1]) => {
                return Err(Unsupported);
            }
            _ => {}
        }
    }
    Ok(())
}

fn check_arm_tail(tail: &[Token<'_>]) -> Result<(), Denial> {
    check_query_tail(tail, true)
}

/// A completed row or query group needs a separator before another group.
fn check_group_tail(tail: &[Token<'_>]) -> Result<(), Denial> {
    if matches!(tail.first(), Some(Open(_))) {
        return Err(Unsupported);
    }
    check_arm_tail(tail)
}

fn check_select(tail: &[Token<'_>]) -> Result<(), Denial> {
    // PostgreSQL can start its projection with a subquery after DISTINCT ON.
    let projection = match tail {
        [Word("DISTINCT"), Word("ON"), Open(n), ..] => &tail[2 + n..],
        _ => tail,
    };
    check_arm_tail(query_operand(projection)?)
}

fn check_set_operand(tail: &[Token<'_>]) -> Result<(), Denial> {
    let mut arm = query_operand(tail)?;
    let mut grouped = false;
    // A parenthesized operand can itself begin with a grouped query.
    // Check each suffix once, without recursively descending the groups.
    while let [Open(n), ..] = arm {
        check_group_tail(&arm[*n..])?;
        arm = &arm[1..n - 1];
        grouped = true;
    }
    match arm {
        // The body scan checks each SELECT and nested WITH separately.
        [Word("SELECT"), ..] => Ok(()),
        [Word("WITH"), ..] if grouped => Ok(()),
        [Word("VALUES"), rows @ ..] => check_values(rows),
        [Word("TABLE"), Word(_) | Quoted(_), ..] => check_arm_tail(&arm[1..]),
        _ => Err(Unsupported),
    }
}

/// Only the first source keyword matters. An INSERT target named value
/// and PostgreSQL's OVERRIDING ... VALUE must not end the search.
fn check_write_source(command: &str, body: &[Token<'_>]) -> Result<(), Denial> {
    if command != "INSERT" {
        return check_query_tail(body, false);
    }
    if body.is_empty() {
        return Err(Unsupported);
    }
    for (i, token) in outer_tokens(body) {
        let tail = &body[i + 1..];
        match token {
            // A target column list can precede a grouped query source.
            Open(n) if query_head(unwrapped(&body[i..i + n])) => {
                return check_group_tail(&body[i + n..]);
            }
            Word("WITH") => return check_with(tail),
            Word("SELECT") => return Ok(()), // checked by the body scan
            Word("VALUES" | "TABLE") => return check_arm_tail(tail),
            Word("SET") => return check_query_tail(tail, false),
            Word("VALUE") if matches!(tail, [Open(_), ..])
                && !insert_prefix(&body[..i])
                && !matches!(&body[..i], [.., Word("INTO")]
                    | [.., Word("OVERRIDING"), Word("SYSTEM" | "USER")]) => {
                return check_query_tail(tail, false);
            }
            _ => {}
        }
    }
    Ok(())
}

/// A nested source may start without SELECT. Inspect siblings only, leaving
/// the contents of each group to the flat body scan. In particular, never
/// unwrap a whole chain again at every opening parenthesis.
fn check_nested_source(group: &[Token<'_>]) -> Result<(), Denial> {
    match group {
        [Word("WITH"), tail @ ..] => check_with(tail),
        [Word("VALUES" | "TABLE"), tail @ ..] if query_head(group) => check_arm_tail(tail),
        [Open(n), ..] if *n < group.len() && query_head(unwrapped(&group[..*n])) => {
            check_group_tail(&group[*n..])
        }
        _ => Ok(()),
    }
}

/// Scan every level, including subqueries, even when the outer command can write.
fn check_body(command: &str, body: &[Token<'_>]) -> Result<(), Denial> {
    match command {
        "SELECT" => check_select(body)?,
        "INSERT" | "UPDATE" | "DELETE" => check_write_source(command, body)?,
        _ => {}
    }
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
            Word("SELECT") if i == 0 || body[i - 1] != Symbol(b'.') => {
                check_select(&body[i + 1..])?;
            }
            Word("UNION" | "INTERSECT" | "EXCEPT") if i == 0 || body[i - 1] != Symbol(b'.') => {
                check_set_operand(&body[i + 1..])?;
            }
            // REPLACE(...) is also a scalar string function.
            Word("REPLACE") if !matches!(body.get(i + 1), Some(Open(_))) => {
                return Err(Unsupported);
            }
            // PostgreSQL U&"..." UESCAPE '...' can encode a function name
            // with a custom escape character. Do not guess the decoded name.
            Word("U") => {
                if let [Symbol(b'&'), Quoted(_), Word("UESCAPE"), rest @ ..] = &body[i + 1..] {
                    let escape = rest.strip_prefix(&[Word("E")]).unwrap_or(rest);
                    // PostgreSQL may concatenate string literals across a
                    // newline, including the escape character itself.
                    if let [Quoted(_), more @ ..] = escape {
                        let next = more.iter().find(|t| !matches!(t, Quoted(_)));
                        if matches!(next, Some(Open(_))) {
                            return Err(Unsupported);
                        }
                    }
                }
            }
            Open(n) => {
                // Comments and whitespace leave the last name adjacent
                // to its call. A bare field or alias has no call group.
                if i > 0 && blocked_function(body[i - 1], *n > 2) {
                    return Err(Unsupported);
                }
                check_nested_source(&body[i + 1..i + n - 1])?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Visit each group once at its opening token. Skip qualified words and
/// stop at the enclosing close if the slice starts partway through a query.
fn outer_tokens<'a>(tokens: &'a [Token<'a>]) -> impl Iterator<Item = (usize, Token<'a>)> + 'a {
    let mut i = 0;
    std::iter::from_fn(move || {
        while let Some(&token) = tokens.get(i) {
            let index = i;
            i += 1;
            match token {
                Open(n) => i = index + n,
                Symbol(b')') => return None,
                Word(_) if index > 0 && tokens[index - 1] == Symbol(b'.') => continue,
                _ => {}
            }
            return Some((index, token));
        }
        None
    })
}

fn outer_words<'a>(tokens: &'a [Token<'a>]) -> impl Iterator<Item = (usize, &'a str)> + 'a {
    outer_tokens(tokens).filter_map(|(i, token)| match token {
        Word(word) => Some((i, word)),
        _ => None,
    })
}

fn outer_keyword(tokens: &[Token<'_>], keywords: &[&str]) -> Option<usize> {
    outer_words(tokens).find_map(|(i, word)| keywords.contains(&word).then_some(i))
}

/// Compare decimal spellings without converting arbitrarily long numbers.
fn decimal<'a>(mut tokens: &'a [Token<'a>]) -> Option<&'a str> {
    loop {
        match unwrapped(tokens) {
            [Symbol(b'+'), rest @ ..] => tokens = rest,
            [Word(n)] if n.bytes().all(|c| c.is_ascii_digit()) => {
                return Some(n.trim_start_matches('0'));
            }
            _ => return None,
        }
    }
}

fn literal<'a>(tokens: &'a [Token<'a>], null_safe: bool) -> Option<&'a str> {
    match unwrapped(tokens) {
        [Quoted(raw)] if raw.starts_with('\'') => Some(raw),
        [Word(value @ ("TRUE" | "FALSE"))] => Some(value),
        [Word("NULL")] if null_safe => Some("NULL"),
        _ => decimal(tokens),
    }
}

/// Only compare whole literal operands. NULL = NULL is unknown, whereas
/// NULL IS NULL and the null-safe equality operators return true.
fn literal_truth(term: &[Token<'_>]) -> bool {
    let Some((i, _)) = outer_tokens(term).find(|(_, t)| {
        matches!(t, Symbol(b'=' | b'<') | Word("IS"))
    }) else {
        return false;
    };
    if matches!(&term[i..], [Word("IS"), Word("NOT"), Word("NULL")]) {
        return literal(&term[..i], false).is_some();
    }
    let (right, null_safe) = match &term[i..] {
        [Symbol(b'='), Symbol(b'='), rest @ ..] | [Symbol(b'='), rest @ ..] => (rest, false),
        [Symbol(b'<'), Symbol(b'='), Symbol(b'>'), rest @ ..]
        | [Word("IS"), Word("NOT"), Word("DISTINCT"), Word("FROM"), rest @ ..]
        | [Word("IS"), rest @ ..] => (rest, true),
        _ => return false,
    };
    literal(&term[..i], null_safe).is_some_and(|left| literal(right, null_safe) == Some(left))
}

/// Strip only negations of a whole boolean literal. Leave comparisons,
/// grouped disjunctions and restricted AND expressions alone.
fn boolean_truth<'a>(mut term: &'a [Token<'a>], driver: Driver) -> bool {
    let mut negated = false;
    loop {
        term = match term {
            [Word("TRUE")] => return !negated,
            [Word("FALSE")] => return negated,
            [Word("NOT"), rest @ ..] => unwrapped(rest),
            [Symbol(b'!'), rest @ ..] if driver == Driver::Mysql => unwrapped(rest),
            _ => return false,
        };
        negated = !negated;
    }
}

/// Reject only complete unrestricted terms, never an equality inside a
/// subquery, function, negation or a restrictive AND expression.
fn check_term(mut term: &[Token<'_>], driver: Driver) -> Result<(), Denial> {
    if boolean_truth(term, driver) || decimal(term) == Some("1") || literal_truth(term) {
        return Err(Unsupported);
    }
    for (i, token) in outer_tokens(term) {
        match token {
            Word("WHERE") => return Err(MissingWhere),
            // In particular, SQLite accepts NOT IN () and it matches every row.
            Word("IN" | "AND" | "NOT" | "IS" | "LIKE" | "EXISTS") | Symbol(b'=' | b'<' | b'>')
                if matches!(term.get(i + 1), Some(Open(n))
                    if unwrapped(&term[i + 1..i + 1 + n]).is_empty()) => {
                return Err(MissingWhere);
            }
            _ => {}
        }
    }
    match term {
        [.., Symbol(b'=' | b'<' | b'>' | b'+' | b'-' | b'*' | b'/' | b'%')] => {
            return Err(MissingWhere);
        }
        [.., Word("AND" | "NOT" | "IS" | "IN" | "LIKE" | "BETWEEN" | "FROM")]
            if !matches!(term, [.., Symbol(b'.'), _]) => {
            return Err(MissingWhere);
        }
        _ => {}
    }
    // A group, unary operator or EXISTS alone is not an operand.
    loop {
        match term {
            [Open(n), ..] => term = &term[1..n - 1],
            [Word("NOT") | Symbol(b'+' | b'-' | b'!' | b'~'), rest @ ..] => term = rest,
            [Word("EXISTS"), Open(n), ..] if !unwrapped(&term[2..*n]).is_empty() => return Ok(()),
            // SQLite also exposes the LIKE operator as like(pattern, value[, escape]).
            [Word("LIKE"), Open(n), ..] if driver == Driver::Sqlite
                && outer_tokens(&term[2..*n]).any(|(_, t)| t == Symbol(b',')) => return Ok(()),
            [Word("CURRENT"), Word("OF")] if driver == Driver::Postgres => {
                return Err(MissingWhere);
            }
            [Word("EXISTS" | "WHERE" | "AND" | "OR" | "RETURNING" | "ORDER" | "LIMIT"
                | "IN" | "IS" | "LIKE" | "BETWEEN"), ..] => {
                return Err(MissingWhere);
            }
            [Word(_) | Quoted(_), ..] => return Ok(()),
            _ => return Err(MissingWhere),
        }
    }
}

/// Check the SET list up to an optional FROM. Commas and equals signs in
/// row targets, calls and scalar queries belong to their own groups.
fn has_assignments(mut set: &[Token<'_>], driver: Driver) -> bool {
    loop {
        let end = outer_tokens(set)
            .find_map(|(i, t)| match t {
                Symbol(b',') => Some(i),
                Word("FROM") if !matches!(&set[..i], [.., Word("DISTINCT")]) => Some(i),
                _ => None,
            })
            .unwrap_or(set.len());
        let assignment = &set[..end];
        let Some((eq, _)) = outer_tokens(assignment).find(|(_, t)| *t == Symbol(b'=')) else {
            return false;
        };
        if unwrapped(&assignment[..eq]).is_empty() || unwrapped(&assignment[eq + 1..]).is_empty() {
            return false;
        }
        match set.get(end) {
            Some(Symbol(b',')) => set = &set[end + 1..],
            Some(Word("FROM")) => return !missing_relation(&set[end + 1..], driver),
            _ => return true,
        }
    }
}

/// A modifier, empty parenthesized name or alias alone is not a relation.
fn missing_relation(tokens: &[Token<'_>], driver: Driver) -> bool {
    let tokens = match (driver, tokens) {
        (Driver::Postgres, [Word("ONLY"), rest @ ..]) => rest,
        _ => tokens,
    };
    match tokens {
        [] | [Word("AS") | Symbol(b','), ..] | [.., Symbol(b',')] => true,
        [.., Word("AS")] if !matches!(tokens, [.., Symbol(b'.'), _]) => true,
        [Open(n), ..] => unwrapped(&tokens[..*n]).is_empty(),
        _ => false,
    }
}

fn check_filter(command: &str, body: &[Token<'_>], driver: Driver) -> Result<(), Denial> {
    let end = outer_keyword(body, &["RETURNING", "ORDER", "LIMIT"]).unwrap_or(body.len());
    let filter = outer_keyword(&body[..end], &["WHERE"]).ok_or(MissingWhere)?;
    let clause = if command == "UPDATE" { "SET" } else { "FROM" };
    let marker = outer_keyword(&body[..filter], &[clause]).ok_or(MissingWhere)?;
    let target = if command == "UPDATE" {
        if !has_assignments(&body[marker + 1..filter], driver) {
            return Err(MissingWhere);
        }
        match (driver, &body[..marker]) {
            (Driver::Mysql, [Word("LOW_PRIORITY"), Word("IGNORE"), rest @ ..])
            | (Driver::Mysql, [Word("LOW_PRIORITY" | "IGNORE"), rest @ ..])
            | (Driver::Sqlite, [
                Word("OR"), Word("ABORT" | "FAIL" | "IGNORE" | "ROLLBACK"), rest @ ..
            ]) => rest,
            (_, target) => target,
        }
    } else {
        let mut target = &body[marker + 1..filter];
        if driver == Driver::Postgres {
            if let Some(i) = outer_keyword(target, &["USING"]) {
                if missing_relation(&target[i + 1..], driver) {
                    return Err(MissingWhere);
                }
                target = &target[..i];
            }
        }
        target
    };
    if missing_relation(target, driver) {
        return Err(MissingWhere);
    }
    // Only descend through whole OR branches. A group inside an AND, a
    // subquery or a function stays opaque. Use a heap stack at the byte limit.
    let mut branches = vec![&body[filter + 1..end]];
    while let Some(branch) = branches.pop() {
        let predicate = unwrapped(branch);
        let split = outer_tokens(predicate).find(|(_, t)| matches!(t, Word("OR") | MysqlOr));
        if let Some((i, _)) = split {
            branches.push(&predicate[i + 1..]);
            branches.push(&predicate[..i]);
        } else {
            check_term(predicate, driver)?;
        }
    }
    Ok(())
}

pub(crate) fn check(sql: &str, driver: Driver, read_only: bool) -> Result<(), Denial> {
    if sql.len() > MAX_SQL_BYTES || sql.contains(['\0', '\u{feff}']) {
        return Err(Unsupported);
    }
    let upper = sql.to_ascii_uppercase();
    let tokens = tokenize(sql, &upper, driver)?;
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
    if matches!(*command, "UPDATE" | "DELETE") {
        check_filter(command, body, driver)?;
    }
    match *command {
        "WITH" => check_with(body),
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
    fn internal_calls_are_bounded_before_tokenization() {
        let mut sql = String::from("SELECT '字'");
        sql.push_str(&" ".repeat(MAX_SQL_BYTES - sql.len()));
        assert_eq!(check(&sql, Postgres, true), Ok(()));
        sql.push(' ');
        assert_eq!(check(&sql, Postgres, true), Err(Unsupported));
    }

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
