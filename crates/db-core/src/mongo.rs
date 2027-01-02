//! Read-only MongoDB IPC and policy shared by the desktop driver and MCP.
use crate::{Profile, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MONGO_MAX_PAGE: u32 = 100;
pub const MONGO_MAX_JSON: usize = 64 * 1024;

pub fn valid_mongo_database(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() < 64
        && !name.contains(['/', '\\', '.', ' ', '"', '$', ':', '*', '?', '<', '>', '|'])
        && !name.contains(char::is_control)
}

impl Profile {
    pub fn mongo_auth_source(&self) -> &str {
        if self.auth_source.is_empty() {
            "admin"
        } else {
            &self.auth_source
        }
    }

    pub(crate) fn validate_mongo(&self) -> Result<()> {
        if !crate::registry::is_single_host(&self.host) {
            return Err("MongoDB 主机仅填写单个地址".into());
        }
        if self.timeout_ms > 120_000 {
            return Err("MongoDB 超时不能超过 120000 毫秒".into());
        }
        if [&self.database, &self.auth_source]
            .iter()
            .any(|name| !name.is_empty() && !valid_mongo_database(name))
        {
            return Err("MongoDB 默认库或认证库名称无效".into());
        }
        if self.user.contains(char::is_control)
            || self.user.contains("://")
            || (self.user.contains(':') && self.user.contains('@'))
            || (!self.user.is_empty() && self.user.trim().is_empty())
        {
            return Err("MongoDB 用户名无效，密码请单独填写".into());
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum MongoOperation {
    Collections,
    Stats {
        collection: String,
    },
    Indexes {
        collection: String,
    },
    Find {
        collection: String,
        filter: Value,
        sort: Value,
        projection: Value,
        skip: u32,
        limit: u32,
    },
    Aggregate {
        collection: String,
        pipeline: Value,
        skip: u32,
        limit: u32,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum MongoDenial {
    Invalid(&'static str),
    Dangerous,
}

impl MongoDenial {
    pub fn message(&self) -> String {
        match self {
            Self::Invalid(field) => format!("MongoDB 参数无效或超限（{field}）"),
            Self::Dangerous => "只读模式已拦截 MongoDB 写入阶段或服务器脚本".into(),
        }
    }
}

fn check_json(
    value: &Value,
    field: &'static str,
    depth: usize,
) -> std::result::Result<(), MongoDenial> {
    if depth > 64 {
        return Err(MongoDenial::Invalid(field));
    }
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                if key.contains('\0') {
                    return Err(MongoDenial::Invalid(field));
                }
                // Also check nested pipelines, expressions, and server-side JavaScript.
                if matches!(
                    key.to_ascii_lowercase().as_str(),
                    "$out" | "$merge" | "$where" | "$function" | "$accumulator" | "$code"
                ) {
                    return Err(MongoDenial::Dangerous);
                }
                check_json(item, field, depth + 1)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                check_json(item, field, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

impl MongoOperation {
    pub fn validate(&self, database: &str) -> std::result::Result<(), MongoDenial> {
        use MongoDenial::Invalid;
        if !valid_mongo_database(database) {
            return Err(Invalid("database"));
        }
        let collection = match self {
            Self::Collections => return Ok(()),
            Self::Stats { collection }
            | Self::Indexes { collection }
            | Self::Find { collection, .. }
            | Self::Aggregate { collection, .. } => collection,
        };
        if collection.trim().is_empty()
            || collection.len() > 255
            || collection.contains(char::is_control)
            || collection.contains('$')
        {
            return Err(Invalid("collection"));
        }
        let check = |value: &Value, field| {
            check_json(value, field, 0)?;
            if value.to_string().len() > MONGO_MAX_JSON {
                return Err(Invalid(field));
            }
            Ok(())
        };
        match self {
            Self::Find {
                filter,
                sort,
                projection,
                limit,
                ..
            } => {
                if !(1..=MONGO_MAX_PAGE).contains(limit) {
                    return Err(Invalid("limit"));
                }
                for (field, doc) in [
                    ("filter", filter),
                    ("sort", sort),
                    ("projection", projection),
                ] {
                    if !doc.is_object() {
                        return Err(Invalid(field));
                    }
                    check(doc, field)?;
                }
                if sort
                    .as_object()
                    .unwrap()
                    .iter()
                    .any(|(key, dir)| key.is_empty() || !matches!(dir.as_i64(), Some(1 | -1)))
                {
                    return Err(Invalid("sort"));
                }
            }
            Self::Aggregate {
                pipeline, limit, ..
            } => {
                if !(1..=MONGO_MAX_PAGE).contains(limit) {
                    return Err(Invalid("limit"));
                }
                check(pipeline, "pipeline")?;
                let stages = pipeline.as_array().ok_or(Invalid("pipeline"))?;
                if stages.len() > 998
                    || stages.iter().any(|stage| {
                        !stage.as_object().is_some_and(|map| {
                            map.len() == 1 && map.keys().all(|k| k.starts_with('$') && k.len() > 1)
                        })
                    })
                {
                    return Err(Invalid("pipeline"));
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Default)]
pub struct MongoStats {
    pub name: String,
    pub count: Option<u64>,
    pub size: Option<u64>,
    pub storage: Option<u64>,
    pub index_size: Option<u64>,
    pub indexes: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct MongoIndex {
    pub name: String,
    pub keys: Value,
    pub unique: bool,
    pub sparse: bool,
    pub ttl_seconds: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct MongoDocument {
    pub value: Value,
    pub truncated: bool,
}

#[derive(Debug, Serialize, Default)]
pub struct MongoPage {
    pub documents: Vec<MongoDocument>,
    pub has_more: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Registry, SessionSecrets};
    use serde_json::json;

    fn aggregate(pipeline: Value) -> MongoOperation {
        MongoOperation::Aggregate {
            collection: "orders".into(),
            pipeline,
            skip: 0,
            limit: 50,
        }
    }

    #[test]
    fn nested_writes_and_scripts_are_denied_but_values_are_not_operators() {
        for pipeline in [
            json!([{"$out":"backup"}]),
            json!([{"$merge":{"into":"backup"}}]),
            json!([{"$facet":{"nested":[{"$OuT":"backup"}]}}]),
            json!([{"$lookup":{"pipeline":[{"$merge":"backup"}]}}]),
            json!([{"$match":{"$where":"x"}}]),
            json!([{"$project":{"a":{"$function":{}}}}]),
        ] {
            assert_eq!(
                aggregate(pipeline).validate("shop"),
                Err(MongoDenial::Dangerous)
            );
        }
        assert!(
            aggregate(json!([{"$match":{"text":"$out"}},{"$sort":{"a":1}}]))
                .validate("shop")
                .is_ok()
        );
    }

    #[test]
    fn rejects_malformed_stages_and_oversized_queries() {
        for pipeline in [
            json!({}),
            json!([1]),
            json!([{}]),
            json!([{"match":{}}]),
            json!([{"$match":{},"$sort":{}}]),
            json!([{"$match":{"k":"x".repeat(MONGO_MAX_JSON)}}]),
        ] {
            assert_eq!(
                aggregate(pipeline).validate("db"),
                Err(MongoDenial::Invalid("pipeline"))
            );
        }
        assert!(aggregate(json!([])).validate("a.b").is_err());
    }

    #[test]
    fn find_checks_shape_page_and_sort_direction() {
        let find = |filter, sort, limit| MongoOperation::Find {
            collection: "orders".into(),
            filter,
            sort,
            projection: json!({}),
            skip: 0,
            limit,
        };
        assert!(find(json!({}), json!({"z":1,"a":-1}), 100)
            .validate("shop")
            .is_ok());
        for op in [
            find(json!([]), json!({}), 1),
            find(json!({}), json!({"x":0}), 1),
            find(json!({}), json!({}), 0),
            find(json!({}), json!({}), 101),
            find(json!({"$where":"x"}), json!({}), 1),
        ] {
            assert!(op.validate("shop").is_err());
        }
    }

    #[test]
    fn ipc_uses_the_same_read_only_shape_as_the_browser() {
        let ipc = |operation| {
            serde_json::from_value::<crate::Request>(json!({
                "kind":"mongo", "database":"shop", "operation":operation
            }))
        };
        let request = ipc(
            json!({"action":"find","collection":"orders","skip":0,"limit":20,
            "filter":{"status":"已完成"},"sort":{"z":-1,"a":1},"projection":{"_id":0}}),
        )
        .unwrap();
        let crate::Request::Mongo {
            database,
            operation,
        } = request
        else {
            panic!()
        };
        assert!(operation.validate(&database).is_ok());
        let MongoOperation::Find { sort, .. } = operation else {
            panic!()
        };
        assert_eq!(
            sort.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["z", "a"]
        );
        assert!(ipc(json!({"action":"insert","collection":"orders"})).is_err());
        assert!(ipc(
            json!({"action":"aggregate","collection":"orders","pipeline":[],"skip":0,"limit":20,
            "unexpected":true})
        )
        .is_err());
        let page = crate::Response::MongoDocuments(MongoPage::default());
        assert_eq!(
            serde_json::to_value(page).unwrap(),
            json!({"documents":[], "has_more":false})
        );
    }

    #[test]
    fn auth_source_round_trips_but_password_stays_in_memory() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("connections.json");
        let open = || Registry::open(path.clone(), SessionSecrets::default()).unwrap();
        let mut registry = open();
        let mut p: Profile =
            serde_json::from_value(json!({"id":"m","name":"文档","driver":"mongodb",
            "host":"localhost","port":27017,"user":"","database":"shop","tls":true}))
            .unwrap();
        assert!(p.validate().is_ok());
        p.user = ["demo", "user"].join("_");
        p.auth_source = "admin".into();
        let secret = ["session", "only"].join("-");
        registry.save(p.clone(), Some(secret.clone())).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains(&secret));
        assert_eq!(open().resolve("m").unwrap(), (p.clone(), None));
        p.database = "report".into();
        registry.save(p.clone(), None).unwrap();
        assert_eq!(registry.resolve("m").unwrap().1, Some(secret));
        p.auth_source = "report".into();
        registry.save(p.clone(), None).unwrap();
        assert!(registry.resolve("m").unwrap().1.is_none());
        p.timeout_ms = 120001;
        assert!(p.validate().is_err());
    }
}
