//! Official async client behind the same blocking Session boundary as SQL and Redis.
mod monitor;
use db_core::{
    Cell, Grid, MongoDocument, MongoIndex, MongoOperation, MongoPage, MongoStats, Profile,
    Response, Result, Structure, Table,
};
use futures_util::{stream, StreamExt, TryStreamExt};
use mongodb::{
    bson::{doc, Bson, Document, RawDocument},
    error::ErrorKind,
    options::{ClientOptions, Credential, ServerAddress, Tls, TlsOptions},
    Client, Cursor, Database,
};
use serde_json::Value;
use std::{
    future::Future,
    sync::OnceLock,
    time::{Duration, Instant},
};
use tokio::{
    runtime::{Builder, Runtime},
    time::timeout,
};

const DOC_BYTES: usize = 32 * 1024;
const PAGE_BYTES: usize = 1024 * 1024;
const INVALID_BSON: &str = "无效的 MongoDB 文档";
const READ_ONLY: &str = "MongoDB 仅支持只读文档操作";

pub struct Mongo {
    client: Client,
    runtime: &'static Runtime,
    deadline: Duration,
}

fn options(profile: &Profile, password: Option<&str>) -> Result<ClientOptions> {
    let mut opts = ClientOptions::default();
    let host = profile
        .host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(&profile.host);
    opts.hosts = vec![ServerAddress::Tcp {
        host: host.into(),
        port: Some(profile.port),
    }];
    let ms = if profile.timeout_ms == 0 {
        8000
    } else {
        profile.timeout_ms
    };
    let duration = Duration::from_millis(u64::from(ms));
    opts.connect_timeout = Some(duration);
    opts.server_selection_timeout = Some(duration);
    opts.max_pool_size = Some(4);
    if profile.tls {
        opts.tls = Some(Tls::Enabled(TlsOptions::default()));
    }
    if !profile.user.is_empty() {
        let mut auth = Credential::default();
        auth.username = Some(profile.user.clone());
        auth.password = password.map(str::to_owned);
        auth.source = Some(profile.mongo_auth_source().to_owned());
        opts.credential = Some(auth);
    } else if password.is_some_and(|s| !s.is_empty()) {
        return Err("MongoDB 使用密码时请填写用户名".into());
    }
    Ok(opts)
}

fn mongo_error(error: mongodb::error::Error) -> String {
    match error.kind.as_ref() {
        ErrorKind::Authentication { .. } => "MongoDB 认证失败，请检查用户名、密码和认证库",
        ErrorKind::Command(e) if e.code == 13 => "MongoDB 当前账号没有此操作权限",
        ErrorKind::Command(e) if e.code == 50 => "MongoDB 执行超时",
        ErrorKind::Command(e) => {
            return format!("MongoDB 操作失败（错误码 {}），请检查查询或集合", e.code)
        }
        ErrorKind::Io(_) | ErrorKind::ServerSelection { .. } => {
            "MongoDB 连接失败，请检查地址、TLS 和超时"
        }
        ErrorKind::InvalidArgument { .. } => "MongoDB 连接或查询参数无效",
        _ => "MongoDB 操作失败",
    }
    .into()
}

fn document(value: &Value) -> Result<Document> {
    match Bson::try_from(value.clone()) {
        Ok(Bson::Document(doc)) => Ok(doc),
        _ => Err("请输入合法的 MongoDB 扩展 JSON 对象".into()),
    }
}

// Keep 64-bit integers exact in JavaScript, even inside arrays and embedded documents.
fn extended_json(value: Bson) -> Value {
    match value {
        Bson::Int64(_) => value.into_canonical_extjson(),
        Bson::Document(doc) => Value::Object(
            doc.into_iter()
                .map(|(k, v)| (k, extended_json(v)))
                .collect(),
        ),
        Bson::Array(items) => Value::Array(items.into_iter().map(extended_json).collect()),
        other => other.into_relaxed_extjson(),
    }
}

// Read raw elements before allocating field data. A large string, array, or binary
// payload can be skipped without decoding it or expanding it to base64.
fn preview(raw: &RawDocument, budget: usize) -> Result<MongoDocument> {
    let mut fields = serde_json::Map::new();
    let mut left = budget.saturating_sub(2);
    let mut truncated = false;
    for element in raw.iter_elements() {
        let element = element.map_err(|_| INVALID_BSON)?;
        let key = element.key();
        if key.len() + 12 > left || fields.len() >= 256 {
            truncated = true;
            break;
        }
        let value = if element.len() > left {
            truncated = true;
            Value::String(format!("…（{} 字节，已截断）", element.len()))
        } else {
            extended_json(element.try_into().map_err(|_| INVALID_BSON)?)
        };
        let bytes = serde_json::to_string(key).map_err(|_| INVALID_BSON)?.len()
            + 2
            + value.to_string().len();
        if bytes > left {
            truncated = true;
            break;
        }
        left -= bytes;
        fields.insert(key.into(), value);
    }
    Ok(MongoDocument {
        value: Value::Object(fields),
        truncated,
    })
}

async fn page(mut cursor: Cursor<Document>, limit: u32) -> Result<Response> {
    let mut page = MongoPage::default();
    let max = limit as usize;
    let budget = DOC_BYTES.min(PAGE_BYTES / max);
    while cursor.advance().await.map_err(mongo_error)? {
        if page.documents.len() == max {
            page.has_more = true;
            break;
        }
        page.documents.push(preview(cursor.current(), budget)?);
    }
    Ok(Response::MongoDocuments(page))
}

fn pipeline_with_page(pipeline: &Value, skip: u32, limit: u32) -> Result<Vec<Document>> {
    let mut stages = pipeline
        .as_array()
        .ok_or("聚合管道必须是数组")?
        .iter()
        .map(document)
        .collect::<Result<Vec<_>>>()?;
    if skip != 0 {
        stages.push(doc! {"$skip": i64::from(skip)});
    }
    stages.push(doc! {"$limit": i64::from(limit) + 1});
    Ok(stages)
}

fn stats(name: &str, data: &Document) -> MongoStats {
    let number = |field: &str| match data.get(field)? {
        Bson::Int32(n) => u64::try_from(*n).ok(),
        Bson::Int64(n) => u64::try_from(*n).ok(),
        Bson::Double(n) if n.is_finite() && *n >= 0.0 => Some(*n as u64),
        _ => None,
    };
    MongoStats {
        name: name.into(),
        count: number("count"),
        size: number("size"),
        storage: number("storageSize"),
        indexes: number("nindexes"),
        index_size: number("totalIndexSize"),
    }
}

async fn collection_stats(db: &Database, name: &str) -> Result<MongoStats> {
    let data = db
        .run_command(doc! {"collStats":name})
        .await
        .map_err(mongo_error)?;
    Ok(stats(name, &data))
}

async fn collections(db: &Database, deadline: Duration) -> Result<Response> {
    let start = Instant::now();
    let mut names = db
        .list_collection_names()
        .authorized_collections(true)
        .await
        .map_err(mongo_error)?;
    names.sort();
    let mut rows: Vec<_> = names
        .iter()
        .map(|name| MongoStats {
            name: name.clone(),
            ..Default::default()
        })
        .collect();
    // Avoid an unbounded N+1 scan. Statistics are optional (e.g. restricted grants
    // and views). More collections can request their own stats on selection.
    let enrich = async {
        let mut pending = stream::iter(names.iter().take(32).enumerate())
            .map(|(index, name)| async move { (index, collection_stats(db, name).await) })
            .buffer_unordered(4);
        while let Some((index, result)) = pending.next().await {
            if let Ok(stats) = result {
                rows[index] = stats;
            }
        }
    };
    let remaining = deadline.saturating_sub(start.elapsed());
    let _ = timeout((remaining / 3).min(Duration::from_secs(1)), enrich).await;
    Ok(Response::MongoCollections(rows))
}

impl Mongo {
    pub fn open(profile: &Profile, password: Option<&str>) -> Result<Self> {
        static IO: OnceLock<Result<Runtime>> = OnceLock::new();
        let opts = options(profile, password)?;
        let deadline = opts.connect_timeout.unwrap();
        let runtime = IO
            .get_or_init(|| {
                Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .map_err(|_| "MongoDB 运行时启动失败".into())
            })
            .as_ref()
            .map_err(Clone::clone)?;
        let _guard = runtime.enter();
        let client = Client::with_options(opts).map_err(mongo_error)?;
        Ok(Self {
            client,
            runtime,
            deadline,
        })
    }

    fn wait<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        self.runtime.block_on(async {
            timeout(self.deadline, work)
                .await
                .map_err(|_| "MongoDB 请求超时")?
        })
    }

    async fn execute(&self, db: Database, operation: &MongoOperation) -> Result<Response> {
        match operation {
            MongoOperation::Collections => collections(&db, self.deadline).await,
            MongoOperation::Stats { collection } => Ok(Response::MongoStats(
                collection_stats(&db, collection).await?,
            )),
            MongoOperation::Indexes { collection } => {
                let mut indexes = db
                    .collection::<Document>(collection)
                    .list_indexes()
                    .await
                    .map_err(mongo_error)?;
                let mut rows = Vec::new();
                while let Some(index) = indexes.try_next().await.map_err(mongo_error)? {
                    let opts = index.options.unwrap_or_default();
                    let name = opts.name.unwrap_or_default();
                    rows.push(MongoIndex {
                        unique: name == "_id_" || opts.unique.unwrap_or(false),
                        sparse: opts.sparse.unwrap_or(false),
                        ttl_seconds: opts.expire_after.map(|t| t.as_secs()),
                        keys: extended_json(Bson::Document(index.keys)),
                        name,
                    });
                }
                Ok(Response::MongoIndexes(rows))
            }
            MongoOperation::Find {
                collection,
                filter,
                sort,
                projection,
                skip,
                limit,
            } => {
                let coll = db.collection::<Document>(collection);
                let mut find = coll
                    .find(document(filter)?)
                    .skip(u64::from(*skip))
                    .limit(i64::from(*limit) + 1)
                    .batch_size(*limit + 1)
                    .max_time(self.deadline);
                let sort = document(sort)?;
                if !sort.is_empty() {
                    find = find.sort(sort);
                }
                let projection = document(projection)?;
                if !projection.is_empty() {
                    find = find.projection(projection);
                }
                page(find.await.map_err(mongo_error)?, *limit).await
            }
            MongoOperation::Aggregate {
                collection,
                pipeline,
                skip,
                limit,
            } => {
                let stages = pipeline_with_page(pipeline, *skip, *limit)?;
                let cursor = db
                    .collection::<Document>(collection)
                    .aggregate(stages)
                    .batch_size(*limit + 1)
                    .max_time(self.deadline)
                    .await
                    .map_err(mongo_error)?;
                page(cursor, *limit).await
            }
        }
    }
}

impl super::Session for Mongo {
    fn monitor(&mut self) -> Result<db_core::MonitorReport> {
        Ok(self.statistics())
    }

    fn databases(&mut self) -> Result<Vec<String>> {
        self.wait(async {
            let mut names = self
                .client
                .list_database_names()
                .authorized_databases(true)
                .await
                .map_err(mongo_error)?;
            names.sort();
            Ok(names)
        })
    }
    fn mongo(&mut self, database: &str, operation: &MongoOperation) -> Result<Response> {
        self.wait(self.execute(self.client.database(database), operation))
    }
    fn tables(&mut self) -> Result<Vec<Table>> {
        Err(READ_ONLY.into())
    }
    fn describe(&mut self, _: &Table) -> Result<Structure> {
        Err(READ_ONLY.into())
    }
    fn query(&mut self, _: &str) -> Result<Grid> {
        Err(READ_ONLY.into())
    }
    fn update(&mut self, _: &str, _: Vec<Cell>) -> Result<()> {
        Err(READ_ONLY.into())
    }

    // The official client handles server monitoring and reconnects.
    fn is_connection_error(&self, _: &str) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use db_core::{Driver, Request};
    use mongodb::bson::{oid::ObjectId, spec::BinarySubtype, Binary, DateTime, RawDocumentBuf};
    use serde_json::json;

    fn profile() -> Profile {
        Profile {
            id: "m".into(),
            name: "文档".into(),
            driver: Driver::Mongodb,
            host: "[::1]".into(),
            port: 27017,
            user: String::new(),
            database: "shop".into(),
            auth_source: "admin".into(),
            tls: true,
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
        }
    }

    #[test]
    fn nested_bson_roundtrip_preserves_types_and_long_precision() {
        let original = doc! {
            "_id": ObjectId::new(),
            "detail": { "items":[true, Bson::Null, 7, "中文", i64::MAX, DateTime::from_millis(1_700_000_000_123)] },
            "beforeEpoch":DateTime::from_millis(-42),
            "payload":Binary{subtype: BinarySubtype::Generic,bytes:vec![0,1,255]},
        };
        let raw = RawDocumentBuf::from_document(&original).unwrap();
        let row = preview(&raw, DOC_BYTES).unwrap();
        assert!(!row.truncated);
        assert!(row.value["_id"]["$oid"].is_string());
        assert_eq!(
            row.value["detail"]["items"][4]["$numberLong"],
            i64::MAX.to_string()
        );
        assert!(row.value["detail"]["items"][5]["$date"].is_string());
        assert_eq!(row.value["payload"]["$binary"]["base64"], "AAH/");
        assert_eq!(document(&row.value).unwrap(), original);
    }

    #[test]
    fn malformed_extended_json_returns_a_fixed_error() {
        let value = json!({"_id":{"$oid":"wrong-marker"}});
        assert!(!document(&value).unwrap_err().contains("wrong-marker"));
        assert!(document(&json!({"$date":"2026-01-02T03:04:05Z"})).is_err());
    }

    #[test]
    fn large_fields_are_skipped_and_json_stays_bounded() {
        let raw = RawDocumentBuf::from_document(&doc! {"_id":1,"text":"文".repeat(20000),
        "blob":Binary{subtype: BinarySubtype::Generic,bytes:vec![0;100000]},"ok":true})
        .unwrap();
        let row = preview(&raw, 1024).unwrap();
        assert!(row.truncated);
        assert_eq!(row.value["_id"], 1);
        assert_eq!(row.value["ok"], true);
        assert!(row.value.to_string().len() <= 1024);
    }

    #[test]
    fn preserves_sort_priority_and_paginates_after_user_pipeline() {
        let stages =
            pipeline_with_page(&json!([{"$sort":{"z":-1,"a":1}},{"$limit":50}]), 10, 20).unwrap();
        assert_eq!(
            stages[0]
                .get_document("$sort")
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            ["z", "a"]
        );
        assert_eq!(stages[2], doc! {"$skip":10i64});
        assert_eq!(stages[3], doc! {"$limit":21i64});
        assert_eq!(
            pipeline_with_page(&json!([]), 0, 1).unwrap(),
            [doc! {"$limit":2i64}]
        );
    }

    #[test]
    fn stats_allow_unavailable_fields_and_numeric_widths() {
        let row = stats(
            "events",
            &doc! {"count":12i32, "size":12345678901i64, "storageSize":512.0,"nindexes":-1},
        );
        assert_eq!(row.count, Some(12));
        assert_eq!(row.size, Some(12345678901));
        assert_eq!(row.storage, Some(512));
        assert_eq!(row.indexes, None);
        assert_eq!(row.index_size, None);
    }

    #[test]
    fn endpoint_and_pool_key_include_auth_and_timeout() {
        let mut p = profile();
        let secret = ["test", "session"].join("-");
        assert!(options(&p, Some(&secret)).is_err());
        p.user = ["fixture", "reader"].join("_");
        let opts = options(&p, Some(&secret)).unwrap();
        assert_eq!(opts.connect_timeout, Some(Duration::from_secs(8)));
        assert!(matches!(opts.tls, Some(Tls::Enabled(_))));
        let auth = opts.credential.unwrap();
        assert_eq!(auth.source.as_deref(), Some("admin"));
        assert_eq!(auth.password, Some(secret));
        let key = |p: &Profile| crate::PoolKey::new(p, None, "shop");
        let first = key(&p);
        p.timeout_ms = 1200;
        assert!(first != key(&p));
        let second = key(&p);
        p.auth_source = "shop".into();
        assert!(second != key(&p));
    }

    #[test]
    fn dispatch_denies_cross_driver_and_write_stages_before_connecting() {
        let mut p = profile();
        assert!(crate::run(
            &p,
            None,
            "",
            Request::Query {
                sql: "SELECT 1".into()
            }
        )
        .unwrap_err()
        .contains("只读"));
        let request = || Request::Mongo {
            database: "shop".into(),
            operation: MongoOperation::Aggregate {
                collection: "orders".into(),
                pipeline: json!([{"$merge":"events"}]),
                limit: 10,
                skip: 0,
            },
        };
        assert!(crate::run(&p, None, "", request())
            .unwrap_err()
            .contains("拦截"));
        p.driver = Driver::Redis;
        assert!(crate::run(&p, None, "", request())
            .unwrap_err()
            .contains("只能用于"));
    }
}
