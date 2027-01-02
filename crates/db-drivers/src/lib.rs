//! Synchronous API. Call from a blocking worker, never from the UI thread.
mod mongo;
mod monitor;
mod my;
mod pg;
mod redis;
mod sqlite;
pub mod transfer;

use db_core::*;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

const DEFAULT_PER_KEY_LIMIT: usize = 4;
const DEFAULT_GLOBAL_LIMIT: usize = 16;
const DEFAULT_IDLE_TTL: Duration = Duration::from_secs(5 * 60);

pub fn run(
    profile: &Profile,
    password: Option<&str>,
    database: &str,
    request: Request,
) -> Result<Response> {
    profile.validate()?;
    // A MongoDB client can serve every database on the authorized endpoint.
    // Validate before pool checkout, including requests from non-UI callers.
    match (&request, profile.driver) {
        (Request::Mongo { database, operation }, Driver::Mongodb) => {
            operation.validate(database).map_err(|err| err.message())?;
        }
        (Request::Mongo { .. }, _) => return Err("MongoDB 请求只能用于 MongoDB 连接".into()),
        (Request::ForeignKeys { .. } | Request::PreviewSelect { .. } | Request::RunSelect { .. },
            Driver::Redis | Driver::Mongodb) => return Err("该功能只适用于关系数据库".into()),
        (Request::StopSession { target }, Driver::Mysql | Driver::Postgres) => { target.id()?; }
        (Request::StopSession { .. }, _) => return Err("仅 MySQL 和 PostgreSQL 可终止会话".into()),
        (Request::Databases | Request::Monitor, _) => {}
        (_, Driver::Mongodb) => return Err("MongoDB 仅支持只读文档操作".into()),
        _ => {}
    }
    if let Request::PreviewSelect { plan } = &request {
        // Previews do not check out a connection or send SQL to the server.
        return plan.compile(profile.driver.into()).map(Response::Prepared);
    }
    let redis_db;
    let db = if profile.driver == Driver::Redis && database.is_empty() {
        redis_db = profile.db_index.to_string();
        &redis_db
    } else if database.is_empty() || profile.driver == Driver::Mongodb {
        &profile.database
    } else {
        database
    };
    // Use a fresh control connection outside the query pool. Never retry a
    // cancellation or let a saturated query pool prevent intervention.
    if let Request::StopSession { target } = &request {
        let mut control = open_session(profile, password, db)?;
        monitor::stop(&mut *control, profile.driver, target)?;
        return Ok(Response::Updated);
    }
    let key = PoolKey::new(profile, password, db);
    // A monitor must still be able to list active sessions when all ordinary
    // SQL connections are busy. It must not inherit an editor transaction.
    let pool = if matches!(request, Request::Monitor)
        && matches!(profile.driver, Driver::Mysql | Driver::Postgres)
    {
        monitor_pool()
    } else {
        session_pool()
    };
    execute_with_pool(
        pool,
        key,
        profile.driver,
        &request,
        || open_session(profile, password, db),
    )
}

fn open_session(profile: &Profile, password: Option<&str>, db: &str) -> Result<Box<dyn Session>> {
    match profile.driver {
        Driver::Sqlite => Ok(Box::new(sqlite::Sqlite::open(&profile.database)?)),
        Driver::Mysql => Ok(Box::new(my::Mysql::open(profile, password, db)?)),
        Driver::Postgres => Ok(Box::new(pg::Pg::open(profile, password, db)?)),
        Driver::Mongodb => Ok(Box::new(mongo::Mongo::open(profile, password)?)),
        Driver::Redis => Ok(Box::new(redis::Redis::open(profile, password, db)?)),
    }
}

trait Session: Send {
    fn databases(&mut self) -> Result<Vec<String>>;
    fn tables(&mut self) -> Result<Vec<Table>>;
    fn describe(&mut self, table: &Table) -> Result<Structure>;
    fn query(&mut self, sql: &str) -> Result<Grid>;
    fn select(&mut self, _query: PreparedSelect) -> Result<Grid> {
        Err("仅关系数据库支持查询构建器".into())
    }
    fn update(&mut self, sql: &str, params: Vec<Cell>) -> Result<()>;
    fn mongo(&mut self, _db: &str, _operation: &MongoOperation) -> Result<Response> {
        Err("当前连接不是 MongoDB".into())
    }
    fn monitor(&mut self) -> Result<MonitorReport> {
        Err("当前连接不支持监控".into())
    }
    fn redis_topology(&mut self) -> Result<RedisTopology> {
        Err("当前连接不是 Redis".into())
    }
    fn redis_scan(&mut self, _cursor: &RedisCursor, _pattern: &str, _count: u32) -> Result<RedisKeyPage> {
        Err("当前连接不是 Redis".into())
    }
    fn redis_get_key(&mut self, _key: &str, _cursor: u64, _limit: u32) -> Result<RedisValue> {
        Err("当前连接不是 Redis".into())
    }
    fn redis_delete_key(&mut self, _key: &str) -> Result<bool> {
        Err("当前连接不是 Redis".into())
    }
    fn redis_expire_key(&mut self, _key: &str, _ttl_seconds: i64) -> Result<bool> {
        Err("当前连接不是 Redis".into())
    }
    fn redis_command(&mut self, _command: &str) -> Result<RedisReply> {
        Err("当前连接不是 Redis".into())
    }

    /// Backends may refine this for their native error type. SQL errors leave
    /// a healthy session in the pool, while common transport failures are
    /// discarded by default.
    fn is_connection_error(&self, message: &str) -> bool {
        likely_connection_error(message)
    }
}

// SQLite's public table descriptor uses an empty schema. After describe
// validates it, pin all generated SQL to main so temp cannot take precedence.
fn sql_target(driver: Driver, table: &Table) -> Cow<'_, Table> {
    let mut target = Cow::Borrowed(table);
    if driver == Driver::Sqlite && table.schema.is_empty() {
        target.to_mut().schema = "main".into();
    }
    target
}

fn dispatch(session: &mut dyn Session, driver: Driver, request: &Request) -> Result<Response> {
    Ok(match request {
        Request::Databases => Response::Databases(session.databases()?),
        Request::Tables => Response::Tables(session.tables()?),
        Request::PreviewSelect { plan } => Response::Prepared(plan.compile(driver.into())?),
        Request::RunSelect { plan } => Response::Grid(session.select(plan.compile(driver.into())?)?),
        Request::ForeignKeys { offset } => {
            Response::Grid(session.query(&driver.dialect().foreign_keys_sql(*offset))?)
        }
        Request::Describe { table } => Response::Structure(session.describe(table)?),
        Request::Query { sql } => {
            if sql.trim().is_empty() {
                return Err("请输入 SQL".into());
            }
            Response::Grid(session.query(sql)?)
        }
        Request::Browse { table, page, size } => {
            let schema = session.describe(table)?;
            let target = sql_target(driver, table);
            let sql = driver.page_sql(&target, &schema, *page, *size)?;
            let count = session.query(&format!(
                "SELECT COUNT(*) FROM {}",
                driver.qualified(&target)
            ))?;
            let mut grid = session.query(&sql)?;
            grid.total = Some(
                count
                    .rows
                    .first()
                    .and_then(|r| r.first())
                    .and_then(|c| c.as_ref())
                    .and_then(|v| v.parse().ok())
                    .ok_or("无法读取记录数")?,
            );
            grid.structure = Some(schema);
            Response::Grid(grid)
        }
        Request::Update { table, edit } => {
            let schema = session.describe(table)?;
            let target = sql_target(driver, table);
            let (sql, params) = driver.update_sql(&target, &schema, edit)?;
            session.update(&sql, params)?;
            Response::Updated
        }
        Request::Mongo { database, operation } => session.mongo(database, operation)?,
        Request::StopSession { .. } => return Err("请使用独立控制连接".into()),
        Request::Monitor => Response::Monitor(match driver {
            Driver::Mongodb | Driver::Redis => session.monitor()?,
            _ => monitor::sql(session, driver)?,
        }),
        Request::RedisTopology => Response::RedisTopology(session.redis_topology()?),
        Request::RedisScan { cursor, pattern, count } => {
            if driver != Driver::Redis { return Err("Redis 请求只能用于 Redis 连接".into()); }
            Response::RedisKeys(session.redis_scan(cursor, pattern, *count)?)
        }
        Request::RedisGetKey { key, cursor, limit } => {
            if driver != Driver::Redis { return Err("Redis 请求只能用于 Redis 连接".into()); }
            Response::RedisValue(session.redis_get_key(key, *cursor, *limit)?)
        }
        Request::RedisDeleteKey { key } => {
            if driver != Driver::Redis { return Err("Redis 请求只能用于 Redis 连接".into()); }
            session.redis_delete_key(key)?;
            Response::Updated
        }
        Request::RedisExpireKey { key, ttl_seconds } => {
            if driver != Driver::Redis { return Err("Redis 请求只能用于 Redis 连接".into()); }
            session.redis_expire_key(key, *ttl_seconds)?;
            Response::Updated
        }
        Request::RedisCommand { command } => {
            if driver != Driver::Redis { return Err("Redis 请求只能用于 Redis 连接".into()); }
            Response::RedisReply(session.redis_command(command)?)
        }
    })
}

fn execute_with_pool<F>(
    pool: &SessionPool,
    key: PoolKey,
    driver: Driver,
    request: &Request,
    mut open: F,
) -> Result<Response>
where
    F: FnMut() -> Result<Box<dyn Session>>,
{
    let mut session = pool.checkout(&key, false, || open())?;
    let result = dispatch(&mut *session, driver, request);
    let broken = result
        .as_ref()
        .err()
        .is_some_and(|message| session.is_connection_error(message));
    if !broken {
        pool.release(&key, session, true);
        return result;
    }

    // The failed session is never returned to the idle list. A fresh checkout
    // deliberately skips all idle sessions for this key and opens once.
    pool.release(&key, session, false);
    // A dropped connection leaves the outcome of writes unknown.
    if matches!(
        request,
        Request::RedisDeleteKey { .. } | Request::RedisExpireKey { .. } | Request::RedisCommand { .. }
    ) {
        return result;
    }
    let mut retry = pool.checkout(&key, true, || open())?;
    let retry_result = dispatch(&mut *retry, driver, request);
    let retry_broken = retry_result
        .as_ref()
        .err()
        .is_some_and(|message| retry.is_connection_error(message));
    pool.release(&key, retry, !retry_broken);
    retry_result
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct PoolKey {
    driver: u8,
    host: String,
    port: u16,
    user: String,
    database: String,
    tls: bool,
    auth_source: String,
    redis: RedisMode,
    timeout_ms: u32,
    password: Option<String>,
}

impl PoolKey {
    fn new(profile: &Profile, password: Option<&str>, database: &str) -> Self {
        Self {
            driver: match profile.driver {
                Driver::Mysql => 1,
                Driver::Postgres => 2,
                Driver::Sqlite => 3,
                Driver::Redis => 4,
                Driver::Mongodb => 5,
            },
            host: profile.host.clone(),
            port: profile.port,
            user: profile.user.clone(),
            // SQLite accepts only its configured file path. The request's
            // database selector is a display name and must not split the pool.
            database: if profile.driver == Driver::Sqlite {
                profile.database.clone()
            } else {
                database.to_owned()
            },
            tls: profile.tls,
            auth_source: profile.auth_source.clone(),
            redis: profile.redis.clone(),
            timeout_ms: profile.timeout_ms,
            password: password.map(str::to_owned),
        }
    }
}

#[derive(Clone, Copy)]
struct PoolLimits {
    per_key: usize,
    global: usize,
    idle_ttl: Duration,
}

impl Default for PoolLimits {
    fn default() -> Self {
        Self {
            per_key: DEFAULT_PER_KEY_LIMIT,
            global: DEFAULT_GLOBAL_LIMIT,
            idle_ttl: DEFAULT_IDLE_TTL,
        }
    }
}

struct IdleSession {
    key: PoolKey,
    session: Box<dyn Session>,
    last_used: Instant,
}

struct PoolState {
    idle: Vec<IdleSession>,
    active: HashMap<PoolKey, usize>,
}

impl Default for PoolState {
    fn default() -> Self {
        Self {
            idle: Vec::new(),
            active: HashMap::new(),
        }
    }
}

struct SessionPool {
    limits: PoolLimits,
    state: Mutex<PoolState>,
    changed: Condvar,
}

impl SessionPool {
    fn new(limits: PoolLimits) -> Self {
        Self {
            limits,
            state: Mutex::new(PoolState::default()),
            changed: Condvar::new(),
        }
    }

    fn checkout<F>(
        &self,
        key: &PoolKey,
        fresh: bool,
        factory: F,
    ) -> Result<Box<dyn Session>>
    where
        F: FnOnce() -> Result<Box<dyn Session>>,
    {
        let mut fresh = fresh;
        let mut discarded_idle = false;
        loop {
            let mut state = self.state.lock().map_err(|_| "连接池锁已中毒")?;
            self.expire_idle(&mut state);

            if !fresh {
                if let Some(index) = state.idle.iter().position(|entry| entry.key == *key) {
                    let entry = state.idle.swap_remove(index);
                    *state.active.entry(key.clone()).or_default() += 1;
                    return Ok(entry.session);
                }
            } else if !discarded_idle {
                // Make room for a replacement if another idle session for the
                // same configuration is still present. Never reuse it.
                if let Some(index) = state.idle.iter().position(|entry| entry.key == *key) {
                    state.idle.swap_remove(index);
                }
                discarded_idle = true;
            }

            let active_for_key = state.active.get(key).copied().unwrap_or(0);
            let total = state.idle.len() + state.active.values().sum::<usize>();
            if active_for_key < self.limits.per_key {
                if total < self.limits.global {
                    *state.active.entry(key.clone()).or_default() += 1;
                    drop(state);
                    return match factory() {
                        Ok(session) => Ok(session),
                        Err(error) => {
                            self.cancel_checkout(key);
                            Err(error)
                        }
                    };
                }
                // Idle sessions are safe eviction candidates when the global
                // limit is full. Prefer the oldest one to preserve hot keys.
                if let Some(index) = state
                    .idle
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, entry)| entry.last_used)
                    .map(|(index, _)| index)
                {
                    state.idle.swap_remove(index);
                    *state.active.entry(key.clone()).or_default() += 1;
                    drop(state);
                    return match factory() {
                        Ok(session) => Ok(session),
                        Err(error) => {
                            self.cancel_checkout(key);
                            Err(error)
                        }
                    };
                }
            }

            drop(self.changed.wait(state).map_err(|_| "连接池锁已中毒")?);
            // A fresh checkout remains fresh after waiting. The one matching
            // idle entry already discarded is enough to force a new session.
            fresh = fresh || discarded_idle;
        }
    }

    fn cancel_checkout(&self, key: &PoolKey) {
        if let Ok(mut state) = self.state.lock() {
            decrement_active(&mut state, key);
        }
        self.changed.notify_all();
    }

    fn release(&self, key: &PoolKey, session: Box<dyn Session>, reusable: bool) {
        if let Ok(mut state) = self.state.lock() {
            decrement_active(&mut state, key);
            if reusable {
                state.idle.push(IdleSession {
                    key: key.clone(),
                    session,
                    last_used: Instant::now(),
                });
            }
        }
        self.changed.notify_all();
    }

    fn expire_idle(&self, state: &mut PoolState) {
        let ttl = self.limits.idle_ttl;
        state
            .idle
            .retain(|entry| entry.last_used.elapsed() < ttl);
    }
}

fn decrement_active(state: &mut PoolState, key: &PoolKey) {
    if let Some(count) = state.active.get_mut(key) {
        *count -= 1;
        if *count == 0 {
            state.active.remove(key);
        }
    }
}

fn monitor_pool() -> &'static SessionPool {
    static POOL: OnceLock<SessionPool> = OnceLock::new();
    POOL.get_or_init(|| SessionPool::new(PoolLimits {
        per_key: 1,
        global: 4,
        idle_ttl: Duration::from_secs(90),
    }))
}

fn session_pool() -> &'static SessionPool {
    static POOL: OnceLock<SessionPool> = OnceLock::new();
    POOL.get_or_init(|| SessionPool::new(PoolLimits::default()))
}

fn likely_connection_error(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    [
        "connection reset",
        "connection refused",
        "connection closed",
        "connection lost",
        "server has gone away",
        "broken pipe",
        "timed out",
        "eof",
    ]
    .iter()
    .any(|fragment| message.contains(fragment))
}

fn check_count(count: u64) -> Result<()> {
    if count == 1 {
        Ok(())
    } else {
        Err(format!("更新影响了 {count} 行，预期 1 行，请刷新后重试"))
    }
}

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn binary(value: &[u8]) -> String {
    format!("[二进制 · {} 字节]", value.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn server_sql_targets_keep_native_quoting_and_parameters() {
        let column = |name: &str, pk| Column {
            name: name.into(),
            data_type: "TEXT".into(),
            nullable: false,
            pk,
            read_only: false,
        };
        let structure = Structure {
            columns: vec![column("id", 1), column("name", 0)],
            indexes: vec![],
        };
        let edit = Edit {
            column: "name".into(),
            value: Some("new".into()),
            keys: [("id".into(), "1".into())].into(),
        };
        for (driver, schema, expected, update) in [
            (
                Driver::Mysql,
                "",
                "`order`",
                "UPDATE `order` SET `name` = ? WHERE `id` = ?",
            ),
            (
                Driver::Postgres,
                "public",
                r#""public"."order""#,
                r#"UPDATE "public"."order" SET "name" = $1 WHERE "id" = $2"#,
            ),
        ] {
            let table = Table {
                schema: schema.into(),
                name: "order".into(),
                view: false,
            };
            let target = sql_target(driver, &table);
            assert_eq!(driver.qualified(&target), expected);
            let page = driver.page_sql(&target, &structure, 1, 10).unwrap();
            assert!(page.starts_with(&format!("SELECT * FROM {expected} ORDER BY ")));
            let (sql, params) = driver.update_sql(&target, &structure, &edit).unwrap();
            assert_eq!(sql, update);
            assert_eq!(params, [Some("new".into()), Some("1".into())]);
        }
    }

    struct FakeSession {
        id: usize,
        broken: bool,
    }

    impl Session for FakeSession {
        fn databases(&mut self) -> Result<Vec<String>> {
            Ok(vec!["fake".into()])
        }

        fn tables(&mut self) -> Result<Vec<Table>> {
            Ok(Vec::new())
        }

        fn describe(&mut self, _table: &Table) -> Result<Structure> {
            Ok(Structure::default())
        }

        fn query(&mut self, _sql: &str) -> Result<Grid> {
            if self.broken {
                Err("connection reset by peer".into())
            } else {
                Ok(Grid {
                    columns: vec!["session".into()],
                    rows: vec![vec![Some(self.id.to_string())]],
                    ..Grid::default()
                })
            }
        }

        fn update(&mut self, _sql: &str, _params: Vec<Cell>) -> Result<()> {
            Ok(())
        }

        fn is_connection_error(&self, message: &str) -> bool {
            likely_connection_error(message)
        }
    }

    fn key(database: &str, password: Option<&str>) -> PoolKey {
        PoolKey {
            driver: 2,
            host: "fake-host".into(),
            port: 5432,
            user: "fake-user".into(),
            database: database.into(),
            tls: false,
            auth_source: String::new(),
            redis: Default::default(),
            timeout_ms: 0,
            password: password.map(str::to_owned),
        }
    }

    fn request() -> Request {
        Request::Query {
            sql: "SELECT 1".into(),
        }
    }

    fn fake_factory(counter: &AtomicUsize, broken: bool) -> Box<dyn Session> {
        let id = counter.fetch_add(1, Ordering::SeqCst) + 1;
        Box::new(FakeSession { id, broken })
    }

    fn session_id(response: Response) -> String {
        match response {
            Response::Grid(grid) => grid.rows[0][0].clone().unwrap(),
            _ => panic!("expected fake grid"),
        }
    }

    #[test]
    fn pool_reuses_a_key_and_isolates_configuration_changes() {
        let pool = SessionPool::new(PoolLimits {
            per_key: 4,
            global: 16,
            idle_ttl: Duration::from_secs(60),
        });
        let opens = AtomicUsize::new(0);
        let request = request();
        let first = execute_with_pool(
            &pool,
            key("app", Some("first")),
            Driver::Postgres,
            &request,
            || Ok(fake_factory(&opens, false)),
        )
        .unwrap();
        assert_eq!(session_id(first), "1");

        let reused = execute_with_pool(
            &pool,
            key("app", Some("first")),
            Driver::Postgres,
            &request,
            || Ok(fake_factory(&opens, false)),
        )
        .unwrap();
        assert_eq!(session_id(reused), "1");

        let password_changed = execute_with_pool(
            &pool,
            key("app", Some("second")),
            Driver::Postgres,
            &request,
            || Ok(fake_factory(&opens, false)),
        )
        .unwrap();
        assert_eq!(session_id(password_changed), "2");

        let address_changed = PoolKey {
            host: "other-host".into(),
            ..key("app", Some("first"))
        };
        let address = execute_with_pool(
            &pool,
            address_changed,
            Driver::Postgres,
            &request,
            || Ok(fake_factory(&opens, false)),
        )
        .unwrap();
        assert_eq!(session_id(address), "3");
        assert_eq!(opens.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn pool_enforces_per_key_and_global_limits() {
        let pool = Arc::new(SessionPool::new(PoolLimits {
            per_key: 2,
            global: 3,
            idle_ttl: Duration::from_secs(60),
        }));
        let opens = Arc::new(AtomicUsize::new(0));
        let a = key("a", None);
        let b = key("b", None);
        let held_a1 = pool
            .checkout(&a, false, || Ok(fake_factory(&opens, false)))
            .unwrap();
        let held_a2 = pool
            .checkout(&a, false, || Ok(fake_factory(&opens, false)))
            .unwrap();
        let held_b1 = pool
            .checkout(&b, false, || Ok(fake_factory(&opens, false)))
            .unwrap();
        assert_eq!(opens.load(Ordering::SeqCst), 3);

        let thread_pool = Arc::clone(&pool);
        let thread_opens = Arc::clone(&opens);
        let thread_key = b.clone();
        let waiting_global = thread::spawn(move || {
            let session = thread_pool
                .checkout(&thread_key, false, || Ok(fake_factory(&thread_opens, false)))
                .unwrap();
            thread_pool.release(&thread_key, session, true);
        });
        thread::sleep(Duration::from_millis(25));
        assert_eq!(opens.load(Ordering::SeqCst), 3);
        pool.release(&a, held_a1, true);
        waiting_global.join().unwrap();
        assert_eq!(opens.load(Ordering::SeqCst), 4);

        // Consume the newly idle B session so both per-key slots are active.
        let held_b2 = pool
            .checkout(&b, false, || Ok(fake_factory(&opens, false)))
            .unwrap();
        assert_eq!(opens.load(Ordering::SeqCst), 4);

        let thread_pool = Arc::clone(&pool);
        let thread_opens = Arc::clone(&opens);
        let thread_key = b.clone();
        let waiting_per_key = thread::spawn(move || {
            let session = thread_pool
                .checkout(&thread_key, false, || Ok(fake_factory(&thread_opens, false)))
                .unwrap();
            thread_pool.release(&thread_key, session, true);
        });
        thread::sleep(Duration::from_millis(25));
        assert_eq!(opens.load(Ordering::SeqCst), 4);
        pool.release(&a, held_a2, true);
        // Drop this B session instead of idling it. The remaining B session
        // occupies the per-key limit, so the waiter must open a new one.
        pool.release(&b, held_b1, false);
        waiting_per_key.join().unwrap();
        assert_eq!(opens.load(Ordering::SeqCst), 5);
        pool.release(&b, held_b2, true);
    }

    #[test]
    fn zero_ttl_retires_idle_sessions() {
        let pool = SessionPool::new(PoolLimits {
            per_key: 4,
            global: 16,
            idle_ttl: Duration::ZERO,
        });
        let opens = AtomicUsize::new(0);
        let request = request();
        execute_with_pool(
            &pool,
            key("ttl", None),
            Driver::Postgres,
            &request,
            || Ok(fake_factory(&opens, false)),
        )
        .unwrap();
        execute_with_pool(
            &pool,
            key("ttl", None),
            Driver::Postgres,
            &request,
            || Ok(fake_factory(&opens, false)),
        )
        .unwrap();
        assert_eq!(opens.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn broken_session_is_discarded_and_reconnected_once() {
        let pool = SessionPool::new(PoolLimits::default());
        let opens = AtomicUsize::new(0);
        let request = request();
        let response = execute_with_pool(
            &pool,
            key("retry", None),
            Driver::Postgres,
            &request,
            || {
                let first = opens.load(Ordering::SeqCst) == 0;
                Ok(fake_factory(&opens, first))
            },
        )
        .unwrap();
        assert_eq!(session_id(response), "2");
        assert_eq!(opens.load(Ordering::SeqCst), 2);

        let reused = execute_with_pool(
            &pool,
            key("retry", None),
            Driver::Postgres,
            &request,
            || Ok(fake_factory(&opens, true)),
        )
        .unwrap();
        assert_eq!(session_id(reused), "2");
        assert_eq!(opens.load(Ordering::SeqCst), 2);
    }
}
