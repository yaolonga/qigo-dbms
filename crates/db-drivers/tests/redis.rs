use db_core::{redis_slot, Profile, RedisCursor, RedisMode, Request, Response};
use db_drivers::run;
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicU16, Ordering},
        Arc, Mutex,
    },
    thread,
};

type Log = Arc<Mutex<Vec<String>>>;
struct Server {
    port: u16,
    log: Log,
    closed: Arc<AtomicBool>,
}
impl Server {
    fn new(handler: impl Fn(u16, &str) -> String + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Log::default();
        let closed = Arc::new(AtomicBool::new(false));
        let done = closed.clone();
        let calls = log.clone();
        let handler = Arc::new(handler);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                if done.load(Ordering::Acquire) {
                    break;
                }
                let calls = calls.clone();
                let handler = handler.clone();
                thread::spawn(move || {
                    let mut input = BufReader::new(stream.try_clone().unwrap()).lines();
                    while let Some(Ok(line)) = input.next() {
                        let mut args = vec![];
                        for _ in 0..line[1..].parse::<usize>().unwrap() {
                            input.next().unwrap().unwrap();
                            args.push(input.next().unwrap().unwrap());
                        }
                        let command = args.join(" ");
                        let reply = if matches!(args[0].as_str(), "CLIENT" | "AUTH" | "SELECT") {
                            "+OK\r\n".into()
                        } else {
                            calls.lock().unwrap().push(command.clone());
                            handler(port, &command)
                        };
                        if reply.is_empty() || stream.write_all(reply.as_bytes()).is_err() {
                            break;
                        }
                    }
                });
            }
        });
        Self { port, log, closed }
    }
    fn addr(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }
    fn calls(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        let _ = TcpStream::connect(self.addr());
    }
}
fn profile(mode: RedisMode) -> Profile {
    let mut p:Profile=serde_json::from_value(serde_json::json!({
        "id":"redis","name":"Redis","driver":"redis","user":"","database":"","host":"127.0.0.1","port":6379,"tls":false,"timeout_ms":1500
    })).unwrap();
    p.redis = mode;
    p
}
fn node(port: u16) -> String {
    format!("*3\r\n+127.0.0.1\r\n:{port}\r\n+id\r\n")
}
fn scan(cursor: RedisCursor, count: u32) -> Request {
    Request::RedisScan {
        cursor,
        pattern: "user:*".into(),
        count,
    }
}
fn key(key: &str) -> Request {
    Request::RedisGetKey {
        key: key.into(),
        cursor: 0,
        limit: 10,
    }
}
fn normal(s: &str) -> String {
    match s.split(' ').next().unwrap() {
        "TYPE" => "+string\r\n",
        "PTTL" => ":500\r\n",
        "STRLEN" => ":2\r\n",
        "GETRANGE" => "$2\r\nok\r\n",
        "EXPIRE" | "PERSIST" | "DEL" => ":1\r\n",
        "ROLE" => "*3\r\n+master\r\n:0\r\n*0\r\n",
        _ => "-ERR unexpected command\r\n",
    }
    .into()
}
#[test]
fn cluster_aggregate_resume_match_and_route_writes() {
    let second = Server::new(|_, s| {
        if s.starts_with("SCAN ") {
            "*2\r\n+0\r\n*1\r\n+user:{foo}\r\n".into()
        } else {
            normal(s)
        }
    });
    let port = second.port;
    let first = Server::new(move |p, s| match s {
        "CLUSTER SLOTS" => format!(
            "*2\r\n*4\r\n:0\r\n:8191\r\n{}{}*3\r\n:8192\r\n:16383\r\n{}",
            node(p),
            node(1),
            node(port)
        ),
        _ if s.starts_with("SCAN ") => "*2\r\n+0\r\n*1\r\n+user:{bar}\r\n".into(),
        _ => normal(s),
    });
    let p = profile(RedisMode::Cluster {
        nodes: vec![first.addr()],
    });
    let call = |req| run(&p, None, "", req).unwrap();
    let Response::RedisTopology(report) = call(Request::RedisTopology) else {
        panic!()
    };
    assert_eq!(
        report.nodes[1].primary.as_deref(),
        Some(first.addr().as_str())
    );
    let Response::RedisKeys(page) = call(scan(RedisCursor::Number(0), 10)) else {
        panic!()
    };
    assert_eq!(page.keys.len(), 2);
    assert_eq!(page.cursor, RedisCursor::Number(0));
    let Response::RedisKeys(a) = call(scan(RedisCursor::Number(0), 1)) else {
        panic!()
    };
    let Response::RedisKeys(b) = call(scan(a.cursor, 1)) else {
        panic!()
    };
    assert_ne!(a.keys[0].node, b.keys[0].node);
    assert_eq!(b.cursor, RedisCursor::Number(0));
    assert!(run(
        &p,
        None,
        "",
        scan(RedisCursor::Token("foreign:3333|0".into()), 10)
    )
    .is_err());
    assert!(matches!(call(key("user:{foo}")),Response::RedisValue(v) if v.value=="ok"));
    call(Request::RedisDeleteKey {
        key: "user:{bar}".into(),
    });
    call(Request::RedisExpireKey {
        key: "user:{foo}".into(),
        ttl_seconds: 60,
    });
    assert!(first.calls().contains(&"DEL user:{bar}".into()));
    assert!(second.calls().contains(&"EXPIRE user:{foo} 60".into()));
    assert!(second
        .calls()
        .contains(&"SCAN 0 MATCH user:* COUNT 1".into()));
    assert!(!first.calls().iter().any(|s| s.contains("{foo}")));
    assert!(run(&p, None, "1", key("k")).is_err());
    assert!(run(
        &p,
        None,
        "",
        Request::RedisCommand {
            command: "FLUSHALL".into()
        }
    )
    .is_err());
}
#[test]
fn cluster_moved_cached_ask_is_one_command_only() {
    for redirect in ["MOVED", "ASK"] {
        let other = Server::new(|_, s| {
            if s == "ASKING" {
                "+OK\r\n".into()
            } else {
                normal(s)
            }
        });
        let target = other.addr();
        let seed = Server::new(move |p, s| {
            if s == "CLUSTER SLOTS" {
                format!("*1\r\n*3\r\n:0\r\n:16383\r\n{}", node(p))
            } else {
                format!("-{redirect} {} {target}\r\n", redis_slot(b"foo"))
            }
        });
        let p = profile(RedisMode::Cluster {
            nodes: vec![seed.addr()],
        });
        assert!(
            matches!(run(&p,None,"",key("foo")).unwrap(),Response::RedisValue(v) if v.value=="ok")
        );
        let requests = other.calls();
        if redirect == "ASK" {
            assert_eq!(requests.len(), 8);
            for pair in requests.chunks(2) {
                assert_eq!(pair[0], "ASKING");
            }
        } else {
            assert_eq!(seed.calls(), ["CLUSTER SLOTS", "TYPE foo"]);
            assert_eq!(requests.len(), 4);
        }
    }
}
#[test]
fn sentinel_rechecks_master_after_promotion() {
    let first = Server::new(|_, s| normal(s));
    let second = Server::new(|_, s| normal(s));
    let master = Arc::new(AtomicU16::new(first.port));
    let active = master.clone();
    let sentinel = Server::new(move |_, s| match s {
        "SENTINEL get-master-addr-by-name cache" => {
            format!("*2\r\n+127.0.0.1\r\n+{}\r\n", active.load(Ordering::SeqCst))
        }
        "SENTINEL replicas cache" => "*1\r\n*4\r\n+ip\r\n+127.0.0.1\r\n+port\r\n+6380\r\n".into(),
        _ => normal(s),
    });
    let p = profile(RedisMode::Sentinel {
        nodes: vec![sentinel.addr()],
        master: "cache".into(),
    });
    let Response::RedisTopology(t) = run(&p, None, "2", Request::RedisTopology).unwrap() else {
        panic!()
    };
    assert_eq!(t.nodes[0].address, first.addr());
    assert_eq!(t.nodes[1].role, "replica");
    master.store(second.port, Ordering::SeqCst);
    run(&p, None, "2", key("after")).unwrap();
    assert_eq!(first.calls(), ["ROLE"]);
    assert!(second.calls().contains(&"TYPE after".into()));
}
#[test]
fn sentinel_readonly_refresh_and_retry_once() {
    let promoted = Server::new(|_, s| normal(s));
    let active = Arc::new(AtomicU16::new(0));
    let port = promoted.port;
    let change = active.clone();
    let primary = Server::new(move |_, s| {
        if s.starts_with("DEL ") {
            change.store(port, Ordering::SeqCst);
            "-READONLY demoted\r\n".into()
        } else {
            normal(s)
        }
    });
    active.store(primary.port, Ordering::SeqCst);
    let sentinel = Server::new(move |_, _| {
        format!("*2\r\n+127.0.0.1\r\n+{}\r\n", active.load(Ordering::SeqCst))
    });
    let p = profile(RedisMode::Sentinel {
        nodes: vec![sentinel.addr()],
        master: "cache".into(),
    });
    run(&p, None, "", Request::RedisDeleteKey { key: "item".into() }).unwrap();
    assert_eq!(promoted.calls(), ["ROLE", "DEL item"]);
}

#[test]
#[ignore = "requires a disposable local Redis cluster"]
fn live_cluster() {
    let port = std::env::var("QIGO_TEST_CLUSTER_PORT")
        .unwrap()
        .parse::<u16>()
        .unwrap();
    let p = profile(RedisMode::Cluster {
        nodes: vec![format!("127.0.0.1:{port}")],
    });
    let call = |r| run(&p, None, "", r).unwrap();
    let Response::RedisTopology(t) = call(Request::RedisTopology) else {
        panic!()
    };
    assert_eq!(t.nodes.iter().filter(|n| n.role == "master").count(), 3);
    let Response::Monitor(m) = call(Request::Monitor) else {
        panic!()
    };
    assert!(m.metrics.contains(&("已采集节点".into(), "3/3".into())));
    assert!(m.metrics.iter().any(|(k, _)| k == "连接数"));
    let prefix = format!("qigo-test-{}:", std::process::id());
    for i in 0..18 {
        call(Request::RedisCommand {
            command: format!("SET {prefix}{{{i}}} ok EX 60"),
        });
    }
    let mut cursor = RedisCursor::Number(0);
    let mut keys = std::collections::HashSet::new();
    let mut nodes = std::collections::HashSet::new();
    for _ in 0..64 {
        let Response::RedisKeys(page) = call(Request::RedisScan {
            cursor,
            pattern: format!("{prefix}*"),
            count: 2,
        }) else {
            panic!()
        };
        for row in page.keys {
            keys.insert(row.key);
            nodes.insert(row.node);
        }
        cursor = page.cursor;
        if cursor == RedisCursor::Number(0) {
            break;
        }
    }
    assert_eq!(nodes.len(), 3);
    assert_eq!(keys.len(), 18);
    for k in keys {
        assert!(matches!(call(key(&k)),Response::RedisValue(v) if v.value=="ok"));
        call(Request::RedisExpireKey {
            key: k.clone(),
            ttl_seconds: 30,
        });
        call(Request::RedisDeleteKey { key: k });
    }
}
#[test]
#[ignore = "requires a disposable Sentinel monitored pair, trigger failover after first discovery"]
fn live_sentinel() {
    let port = std::env::var("QIGO_TEST_SENTINEL_PORT")
        .unwrap()
        .parse::<u16>()
        .unwrap();
    let p = profile(RedisMode::Sentinel {
        nodes: vec![format!("127.0.0.1:{port}")],
        master: "cache".into(),
    });
    let topology = || run(&p, None, "", Request::RedisTopology);
    let Response::RedisTopology(before) = topology().unwrap() else {
        panic!()
    };
    assert!(before.nodes.iter().any(|n| n.role == "replica"));
    println!("Ready for isolated Sentinel failover");
    for _ in 0..100 {
        thread::sleep(std::time::Duration::from_millis(250));
        if let Ok(Response::RedisTopology(after)) = topology() {
            if before.nodes[0].address != after.nodes[0].address {
                let k = format!("qigo-test-{}", std::process::id());
                run(
                    &p,
                    None,
                    "",
                    Request::RedisCommand {
                        command: format!("SET {k} ok EX 60"),
                    },
                )
                .unwrap();
                assert!(
                    matches!(run(&p,None,"",key(&k)).unwrap(),Response::RedisValue(v) if v.value=="ok")
                );
                return;
            }
        }
    }
    panic!("Sentinel did not switch masters")
}

#[test]
fn redis_monitor_info_slowlog_and_denied_access() {
    for allowed in [true, false] {
        let node = Server::new(move |_, s| match s {
            "PING" => "+PONG\r\n".into(),
            "INFO" => {
                let data="used_memory:1048576\r\nkeyspace_hits:3\r\nkeyspace_misses:1\r\nconnected_clients:7\r\n";
                format!("${}\r\n{data}\r\n", data.len())
            }
            "SLOWLOG GET 30" if allowed => {
                "*1\r\n*4\r\n:10\r\n:1700000000\r\n:12500\r\n*2\r\n+GET\r\n+hidden-argument\r\n"
                    .into()
            }
            _ => "-NOPERM ACL\r\n".into(),
        });
        let mut p = profile(RedisMode::Standalone);
        p.port = node.port;
        let Response::Monitor(m) = run(&p, None, "", Request::Monitor).unwrap() else {
            panic!()
        };
        assert!(m.metrics.contains(&("键命中率".into(), "75.00%".into())));
        if allowed {
            assert_eq!(m.slow.rows[0][0].as_deref(), Some("12.500"));
            assert!(!serde_json::to_string(&m)
                .unwrap()
                .contains("hidden-argument"));
        } else {
            assert!(m.warnings.iter().any(|s| s.contains("权限")));
        }
    }
}

#[test]
fn lossless_scan_and_hash_cursor_through_json() {
    let node = Server::new(|_, s| match s {
        "PING" => "+PONG\r\n".into(),
        "SCAN 0 MATCH user:* COUNT 10" | "HSCAN h 0 COUNT 10" => {
            "*2\r\n+18446744073709551615\r\n*0\r\n".into()
        }
        "SCAN 18446744073709551615 MATCH user:* COUNT 10"
        | "HSCAN h 18446744073709551615 COUNT 10" => "*2\r\n+0\r\n*0\r\n".into(),
        "TYPE h" => "+hash\r\n".into(),
        _ => normal(s),
    });
    let mut p = profile(RedisMode::Standalone);
    p.port = node.port;
    for mut request in [
        serde_json::json!({"kind":"redisScan","cursor":0,"pattern":"user:*","count":10}),
        serde_json::json!({"kind":"redisGetKey","cursor":0,"key":"h","limit":10}),
    ] {
        for expected in [
            serde_json::json!(u64::MAX.to_string()),
            serde_json::json!(0),
        ] {
            let r = run(
                &p,
                None,
                "",
                serde_json::from_value(request.clone()).unwrap(),
            )
            .unwrap();
            let value = serde_json::to_value(r).unwrap();
            assert_eq!(value["cursor"], expected);
            request["cursor"] = value["cursor"].clone();
        }
    }
}
#[test]
fn disconnected_writes_are_not_replayed() {
    let node = Server::new(|_, s| {
        if s == "PING" {
            "+PONG\r\n".into()
        } else {
            String::new()
        }
    });
    let mut p = profile(RedisMode::Standalone);
    p.port = node.port;
    assert!(run(&p, None, "", Request::RedisDeleteKey { key: "once".into() }).is_err());
    assert_eq!(node.calls(), ["PING", "DEL once"]);
}
