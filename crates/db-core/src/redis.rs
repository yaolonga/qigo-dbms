//! Redis command policy and small RESP helpers shared by the driver and MCP.
//! The production driver uses redis-rs for I/O. These helpers keep command
//! parsing and safety decisions deterministic and independently testable.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RespValue {
    Simple(String),
    Error(String),
    Integer(i64),
    Bulk(Vec<u8>),
    Null,
    Array(Vec<RespValue>),
}

pub fn parse_redis_command(input: &str) -> Result<Vec<String>, String> {
    if input.trim().is_empty() || input.contains('\0') {
        return Err("请输入 Redis 命令".into());
    }
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut started = false;
    for ch in input.chars() {
        if ch == '\0' || ch.is_control() {
            return Err("Redis 命令含有无效字符".into());
        }
        if escaped {
            word.push(ch);
            escaped = false;
            started = true;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            started = true;
            continue;
        }
        if let Some(end) = quote {
            if ch == end {
                quote = None;
            } else {
                word.push(ch);
            }
            started = true;
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                started = true;
            }
            c if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            _ => {
                word.push(ch);
                started = true;
            }
        }
    }
    if escaped || quote.is_some() {
        return Err("Redis 命令引号或转义未闭合".into());
    }
    if started {
        words.push(word);
    }
    if words.is_empty() {
        return Err("请输入 Redis 命令".into());
    }
    Ok(words)
}

/// Return true for commands that can clear data, alter server configuration,
/// inspect all keys, or otherwise escape the normal key-scoped workflow.
pub fn dangerous_redis_command(args: &[String]) -> bool {
    let Some(command) = args.first() else { return false };
    matches!(command.to_ascii_uppercase().as_str(),
        "FLUSHALL" | "FLUSHDB" | "SHUTDOWN" | "CONFIG" | "KEYS" |
        "DEBUG" | "MONITOR" | "SAVE" | "BGSAVE" | "BGREWRITEAOF" |
        "SLAVEOF" | "REPLICAOF" | "SWAPDB" | "MIGRATE" | "PSYNC" |
        "SYNC" | "ACL" | "COMMAND" | "MODULE" | "SCRIPT" | "FUNCTION" |
        "EVAL" | "EVALSHA" | "FCALL" | "FCALL_RO" | "RESTORE" | "DUMP" |
        "SELECT" | "CLIENT" | "LATENCY" | "SLOWLOG" | "CLUSTER" | "SENTINEL" |
        "ASKING" | "READONLY" | "READWRITE" | "FAILOVER" | "AUTH" | "HELLO")
}

/// A conservative read-only allowlist for MCP's read-only grants.
pub fn is_read_only_redis_command(args: &[String]) -> bool {
    let Some(command) = args.first() else { return false };
    matches!(command.to_ascii_uppercase().as_str(),
        "PING" | "ECHO" | "GET" | "MGET" | "GETRANGE" | "STRLEN" |
        "EXISTS" | "TYPE" | "TTL" | "PTTL" | "SCAN" |
        "HGET" | "HMGET" | "HGETALL" | "HKEYS" | "HLEN" | "HSCAN" |
        "LRANGE" | "LLEN" | "LINDEX" | "SCARD" | "SMEMBERS" | "SISMEMBER" |
        "SSCAN" | "ZRANGE" | "ZRANGEWITHSCORES" | "ZCARD" | "ZSCORE" |
        "ZSCAN" | "XRANGE" | "XREVRANGE" | "XLEN" | "XINFO" |
        "INFO" | "DBSIZE" | "ROLE" | "TIME" | "VERSION")
}

pub fn pack_resp_command(args: &[String]) -> Result<Vec<u8>, String> {
    if args.is_empty() {
        return Err("Redis 命令不能为空".into());
    }
    let mut output = format!("*{}\r\n", args.len()).into_bytes();
    for arg in args {
        if arg.contains('\0') || arg.contains('\r') || arg.contains('\n') {
            return Err("Redis 命令参数含有无效换行字符".into());
        }
        output.extend_from_slice(format!("${}\r\n", arg.as_bytes().len()).as_bytes());
        output.extend_from_slice(arg.as_bytes());
        output.extend_from_slice(b"\r\n");
    }
    Ok(output)
}

pub fn parse_resp_value(input: &[u8]) -> Result<(RespValue, usize), String> {
    parse_resp_at(input, 0)
}

fn line(input: &[u8], start: usize) -> Result<(&[u8], usize), String> {
    let Some(relative) = input[start..].windows(2).position(|pair| pair == b"\r\n") else {
        return Err("RESP 响应不完整".into());
    };
    let end = start + relative;
    Ok((&input[start..end], end + 2))
}

fn parse_number(bytes: &[u8]) -> Result<i64, String> {
    std::str::from_utf8(bytes).map_err(|_| "RESP 数字无效".to_owned())?
        .parse().map_err(|_| "RESP 数字无效".into())
}

fn parse_resp_at(input: &[u8], start: usize) -> Result<(RespValue, usize), String> {
    let Some(&kind) = input.get(start) else { return Err("RESP 响应不完整".into()) };
    let (payload, mut next) = line(input, start + 1)?;
    match kind {
        b'+' => Ok((RespValue::Simple(String::from_utf8_lossy(payload).into()), next)),
        b'-' => Ok((RespValue::Error(String::from_utf8_lossy(payload).into()), next)),
        b':' => Ok((RespValue::Integer(parse_number(payload)?), next)),
        b'$' => {
            let len = parse_number(payload)?;
            if len < 0 { return Ok((RespValue::Null, next)); }
            let end = next.checked_add(len as usize).and_then(|n| n.checked_add(2))
                .ok_or("RESP 长度溢出")?;
            if end > input.len() || &input[next + len as usize..end] != b"\r\n" {
                return Err("RESP 响应不完整".into());
            }
            let value = input[next..next + len as usize].to_vec();
            next = end;
            Ok((RespValue::Bulk(value), next))
        }
        b'*' => {
            let len = parse_number(payload)?;
            if len < 0 { return Ok((RespValue::Null, next)); }
            let mut values = Vec::with_capacity(len as usize);
            for _ in 0..len {
                let (value, consumed) = parse_resp_at(input, next)?;
                values.push(value);
                next = consumed;
            }
            Ok((RespValue::Array(values), next))
        }
        _ => Err("RESP 类型字节无效".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_parser_preserves_quoted_spaces_and_escapes() {
        assert_eq!(parse_redis_command("SET 'a b' \"x\\\"y\"").unwrap(),
            ["SET", "a b", "x\"y"]);
        assert!(parse_redis_command("SET 'unterminated").is_err());
    }

    #[test]
    fn dangerous_and_read_only_policies_are_case_insensitive() {
        assert!(dangerous_redis_command(&["flushall".into()]));
        assert!(dangerous_redis_command(&["CONFIG".into(), "GET".into()]));
        assert!(dangerous_redis_command(&["EVAL".into()]));
        assert!(dangerous_redis_command(&["SELECT".into(), "1".into()]));
        assert!(is_read_only_redis_command(&["hscan".into(), "key".into()]));
        assert!(!is_read_only_redis_command(&["touch".into(), "key".into()]));
        assert!(!is_read_only_redis_command(&["set".into(), "key".into()]));
    }

    #[test]
    fn resp_command_and_parser_cover_binary_safe_bulk_and_nested_array() {
        let packed = pack_resp_command(&["GET".into(), "a b".into()]).unwrap();
        assert_eq!(packed, b"*2\r\n$3\r\nGET\r\n$3\r\na b\r\n");
        let (value, consumed) = parse_resp_value(b"*2\r\n:1\r\n$3\r\nabc\r\n").unwrap();
        assert_eq!(consumed, 17);
        assert_eq!(value, RespValue::Array(vec![RespValue::Integer(1), RespValue::Bulk(b"abc".to_vec())]));
        assert!(parse_resp_value(b"$4\r\na").is_err());
    }
}
