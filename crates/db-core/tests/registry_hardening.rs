use db_core::{DatabaseKind, Driver, Profile, Registry, SecretStore, SessionSecrets};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    fs,
    path::Path,
};
use tempfile::tempdir;

fn profile(id: &str) -> Profile {
    Profile {
        id: id.into(),
        name: "连接样例".into(),
        driver: Driver::Postgres,
        host: "db.invalid".into(),
        port: 5432,
        user: "example".into(),
        database: String::new(),
        tls: true,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
    }
}

fn open(path: &Path) -> Registry {
    Registry::open(path.to_owned(), SessionSecrets::default()).unwrap()
}

fn reject_file(path: &Path, bytes: &[u8], reason: &str) {
    fs::write(path, bytes).unwrap();
    let error = Registry::open(path.to_owned(), SessionSecrets::default())
        .err()
        .expect("invalid registry accepted");
    assert!(error.contains(reason), "{error}");
    assert!(!error.contains("fake-marker"));
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn duplicate_ids_are_compared_after_json_unescaping_without_case_folding() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let a = profile("A雪");
    let b = profile("a雪");
    let mut profiles = serde_json::to_string(&[&a, &b, &profile("last")]).unwrap();
    profiles = profiles.replace("last", r"\u0041\u96ea");
    reject_file(&path, profiles.as_bytes(), "第 3 个连接的 ID 重复");

    fs::write(&path, serde_json::to_vec(&[&a, &b]).unwrap()).unwrap();
    let mut registry = open(&path);
    let mut edited = a;
    edited.name = "同一 ID".into();
    registry.save(edited.clone(), None).unwrap();
    assert_eq!(open(&path).list(), &[edited, b]);
}

#[test]
fn invalid_edits_and_invalid_second_records_have_no_partial_effect() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let bad_path = dir.path().join("bad.json");
    let mut registry = open(&path);
    let good = profile("keep");
    registry.save(good.clone(), Some("fake-old".into())).unwrap();
    let before = fs::read(&path).unwrap();
    for (field, value, reason) in [
        ("name", json!(""), "名称"),
        ("name", json!("\u{a0}\u{3000}\t"), "名称"),
        ("host", json!(""), "主机"),
        ("host", json!("fake-marker@db.invalid"), "主机"),
        ("host", json!("db.invalid/path"), "主机"),
        ("host", json!("192.0.2.256"), "主机"),
        ("host", json!("192.0.2.01"), "主机"),
        ("host", json!("."), "主机"),
        ("host", json!(".invalid"), "主机"),
        ("host", json!("db..invalid"), "主机"),
        ("host", json!("db.invalid.."), "主机"),
        ("host", json!("fake-marker%40db.invalid"), "主机"),
        ("host", json!("db.invalid:5432"), "主机"),
        ("host", json!("[::1]:5432"), "主机"),
        ("host", json!("2001:::1"), "主机"),
        ("host", json!("[::1"), "主机"),
        ("host", json!("::1%"), "主机"),
        ("host", json!("::1%zone:5432"), "主机"),
        ("host", json!("db.invalid?password=fake-marker"), "主机"),
        ("host", json!("db.invalid#fake-marker"), "主机"),
        ("host", json!("db.invalid;password=fake-marker"), "主机"),
        ("host", json!("host=db.invalid"), "主机"),
        ("host", json!(r"db.invalid\share"), "主机"),
        ("host", json!("db.invalid,other.invalid"), "主机"),
        ("host", json!("db\u{3000}.invalid"), "主机"),
        ("host", json!(" db.invalid"), "主机"),
        ("host", json!("db.invalid\n"), "主机"),
        ("host", json!("db\0.invalid"), "主机"),
        ("port", json!(0), "端口"),
    ] {
        let mut bad = json!(good);
        bad[field] = value;
        let bytes = serde_json::to_vec(&json!([profile("first"), bad])).unwrap();
        let bad: Profile = serde_json::from_value(bad).unwrap();
        for error in [
            registry.save(bad.clone(), Some("fake-marker".into())).unwrap_err(),
            registry.update(bad, None).unwrap_err(),
        ] {
            assert!(error.contains(reason) && !error.contains("fake-marker"));
        }
        assert_eq!(registry.resolve("keep").unwrap(), (good.clone(), Some("fake-old".into())));
        assert_eq!(fs::read(&path).unwrap(), before);
        reject_file(&bad_path, &bytes, reason);
    }
}

#[test]
fn valid_addresses_and_port_extremes_round_trip_without_normalization() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let mut registry = open(&path);
    let mut p = profile("net");
    for (driver, port) in [(Driver::Mysql, 1), (Driver::Postgres, u16::MAX)] {
        p.driver = driver;
        p.port = port;
        for host in [
            "db",
            "db.invalid.",
            "示例.invalid",
            "a.1.2.invalid",
            "192.0.2.1",
            "::1",
            "2001:db8::1",
            "[2001:db8::1]",
            "fe80::1%test0",
        ] {
            p.host = host.into();
            registry.save(p.clone(), None).unwrap();
            assert_eq!(open(&path).list(), std::slice::from_ref(&p));
        }
    }
    p.driver = Driver::Sqlite;
    p.port = 0;
    p.host.clear();
    p.user.clear();
    p.database = "fixture.db".into();
    registry.update(p.clone(), None).unwrap();
    assert_eq!(open(&path).list(), &[p]);
}

#[test]
fn network_ports_never_coerce_json_numbers_strings_or_booleans() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    for driver in [Driver::Mysql, Driver::Postgres] {
        let mut p = profile("second");
        p.driver = driver;
        p.port = 4321;
        let data = serde_json::to_string(&[profile("first"), p]).unwrap();
        for port in ["0", "-1", "65536", "1.0", "1e1", r#""1""#, "true", "null", "[]", "{}"] {
            let bad = data.replace("4321", port);
            reject_file(&path, bad.as_bytes(), "第 2 个连接：网络连接端口");
        }
    }
}

#[test]
fn domestic_dialects_and_unknown_kinds_cannot_select_a_connection_driver() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let mut second = json!(profile("second"));
    for (id, known_dialect) in [
        ("dm", true),
        ("kingbasees", true),
        ("opengauss", true),
        ("gaussdb", true),
        ("oceanbase", true),
        ("tidb", true),
        ("kingbase", false),
        ("openGauss", false),
        ("oceanbase-oracle", false),
        ("tidb ", false),
        ("fake-marker", false),
    ] {
        assert_eq!(id.parse::<DatabaseKind>().is_ok(), known_dialect);
        second["driver"] = json!(id);
        let data = serde_json::to_vec(&json!([profile("first"), second])).unwrap();
        reject_file(&path, &data, "第 2 个连接：未知连接驱动");
    }
}

#[test]
fn truncated_or_corrupt_suffix_never_exposes_a_valid_prefix() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let first = serde_json::to_string(&profile("first")).unwrap();
    let second = serde_json::to_string(&profile("fake-marker")).unwrap();
    let valid = format!("[{first},{second}]");
    let split = valid.rfind('连').unwrap() + 1;
    for cut in [0, 1, first.len() + 1, first.len() + 2, split, valid.len() - 2, valid.len() - 1] {
        reject_file(&path, &valid.as_bytes()[..cut], "连接文件格式错误");
    }
    for bad in [
        format!("{valid}[]"),
        format!("{valid}\0"),
        format!("[{first},{second},]"),
        valid.replace("fake-marker", r"\uD800"),
        valid.replace("fake-marker", r#"fake-marker","\u0069d":"other"#),
        valid.replace("fake-marker", r#"fake-marker","port":42,"other":"ok"#),
    ] {
        reject_file(&path, bad.as_bytes(), "连接文件格式错误");
    }
    fs::write(&path, valid).unwrap();
    assert_eq!(open(&path).list(), &[profile("first"), profile("fake-marker")]);
}

#[test]
fn inline_password_keys_are_detected_after_unescaping_even_with_null_values() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let p = serde_json::to_string(&profile("record")).unwrap();
    for key in [r"Pa\u0073sWoRd", " PASSWORD ", "password\u{3000}"] {
        let bad = p.replacen('{', &format!(r#"{{"{key}":null,"#), 1);
        reject_file(&path, format!("[{bad}]").as_bytes(), "密码");
    }
}

#[derive(Default)]
struct FaultyStore {
    secrets: RefCell<SessionSecrets>,
    fail_after_write: Cell<bool>,
    fail_readback: Cell<bool>,
    refuse_undo: Cell<bool>,
}

impl SecretStore for &FaultyStore {
    fn get(&self, id: &str) -> db_core::Result<Option<String>> {
        if !self.fail_after_write.get() && self.fail_readback.replace(false) {
            return Err("fake-marker: readback".into());
        }
        self.secrets.borrow().get(id)
    }

    fn set(&mut self, id: &str, password: Option<String>) -> db_core::Result<()> {
        let late_failure = self.fail_after_write.replace(false);
        if !late_failure && self.refuse_undo.get() {
            return Err("fake-marker: undo".into());
        }
        self.secrets.borrow_mut().set(id, password)?;
        if late_failure {
            return Err("fake-marker: after write".into());
        }
        Ok(())
    }
}

#[test]
fn late_store_failure_restores_previous_password_and_allows_retry() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let store = FaultyStore::default();
    let mut registry = Registry::open(path.clone(), &store).unwrap();
    let old = profile("a");
    let mut edited = old.clone();
    edited.host = "changed.invalid".into();
    registry.save(old.clone(), Some("fake-old".into())).unwrap();
    let before = fs::read(&path).unwrap();
    for replacement in [Some("fake-marker".into()), None] {
        store.fail_after_write.set(true);
        let error = registry.update(edited.clone(), replacement).unwrap_err();
        assert_eq!(error, "保存连接密码失败");
        assert_eq!(registry.resolve("a").unwrap(), (old.clone(), Some("fake-old".into())));
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    registry.update(edited.clone(), None).unwrap();
    assert_eq!(registry.resolve("a").unwrap(), (edited, None));
}

#[test]
fn failed_late_write_and_failed_undo_block_only_that_id_until_reset() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let store = FaultyStore::default();
    let mut registry = Registry::open(path.clone(), &store).unwrap();
    registry.save(profile("a"), Some("fake-old".into())).unwrap();
    registry.save(profile("b"), Some("fake-other".into())).unwrap();
    let before = fs::read(&path).unwrap();
    store.fail_after_write.set(true);
    store.refuse_undo.set(true);
    let error = registry.update(profile("a"), Some("fake-marker".into())).unwrap_err();
    assert!(error.contains("密码恢复失败") && !error.contains("fake-marker"));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(registry.resolve("a").is_err());
    assert_eq!(registry.resolve("b").unwrap().1.as_deref(), Some("fake-other"));
    store.refuse_undo.set(false);
    registry.update(profile("a"), None).unwrap();
    assert!(registry.resolve("a").is_err());
    registry.update(profile("a"), Some("fake-reset".into())).unwrap();
    assert_eq!(registry.resolve("a").unwrap().1.as_deref(), Some("fake-reset"));
}

#[test]
fn late_failures_on_insert_and_delete_restore_absent_and_present_secrets() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let store = FaultyStore::default();
    let mut registry = Registry::open(path.clone(), &store).unwrap();
    store.fail_after_write.set(true);
    let result = registry.save(profile("a"), Some("fake-marker".into()));
    assert_eq!(result.unwrap_err(), "保存连接密码失败");
    assert!(registry.list().is_empty());
    assert_eq!(store.secrets.borrow().get("a").unwrap(), None);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

    registry.save(profile("a"), Some("fake-old".into())).unwrap();
    let before = fs::read(&path).unwrap();
    store.fail_after_write.set(true);
    store.fail_readback.set(true);
    assert_eq!(registry.delete("a").unwrap_err(), "保存连接密码失败");
    assert_eq!(registry.resolve("a").unwrap().1.as_deref(), Some("fake-old"));
    assert_eq!(fs::read(&path).unwrap(), before);
    registry.delete("a").unwrap();
    assert_eq!(store.secrets.borrow().get("a").unwrap(), None);
    assert!(open(&path).list().is_empty());
}

#[test]
fn staging_failure_leaves_store_untouched_and_retry_succeeds() {
    let dir = tempdir().unwrap();
    let parent = dir.path().join("parent");
    let backup = dir.path().join("backup");
    let path = parent.join("connections.json");
    let store = FaultyStore::default();
    let mut registry = Registry::open(path.clone(), &store).unwrap();
    registry.save(profile("a"), Some("fake-old".into())).unwrap();
    let before = fs::read(&path).unwrap();
    // A file in place of the parent fails even when permission bits are ignored.
    fs::rename(&parent, &backup).unwrap();
    fs::write(&parent, b"fixture").unwrap();
    store.fail_after_write.set(true);
    assert!(registry.save(profile("b"), Some("fake-marker".into())).is_err());
    assert!(store.fail_after_write.get());
    assert_eq!(registry.resolve("a").unwrap().1.as_deref(), Some("fake-old"));
    assert_eq!(registry.list(), &[profile("a")]);
    fs::remove_file(&parent).unwrap();
    fs::rename(&backup, &parent).unwrap();
    assert_eq!(fs::read(&path).unwrap(), before);
    store.fail_after_write.set(false);
    registry.save(profile("b"), None).unwrap();
    assert_eq!(open(&path).list(), &[profile("a"), profile("b")]);
}

#[test]
fn failed_first_publish_removes_speculative_secret_before_retry() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let store = FaultyStore::default();
    let mut registry = Registry::open(path.clone(), &store).unwrap();
    // Force only the final rename to fail, after staging and password storage.
    fs::create_dir(&path).unwrap();
    let error = registry.save(profile("a"), Some("fake-marker".into())).unwrap_err();
    assert!(!error.contains("fake-marker"));
    assert!(registry.list().is_empty());
    assert_eq!(store.secrets.borrow().get("a").unwrap(), None);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    fs::remove_dir(&path).unwrap();
    registry.save(profile("a"), None).unwrap();
    assert_eq!(registry.resolve("a").unwrap(), (profile("a"), None));
    assert_eq!(open(&path).list(), registry.list());
}

struct StagingProbe<'a> {
    path: &'a Path,
    secrets: SessionSecrets,
    snapshots: &'a RefCell<Vec<Value>>,
}

impl SecretStore for StagingProbe<'_> {
    fn get(&self, id: &str) -> db_core::Result<Option<String>> {
        self.secrets.get(id)
    }

    fn set(&mut self, id: &str, password: Option<String>) -> db_core::Result<()> {
        // Observe the staged bytes before they can be published or discarded.
        let mut files = fs::read_dir(self.path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|file| file != self.path);
        let data = fs::read_to_string(files.next().unwrap()).unwrap();
        assert!(files.next().is_none());
        assert!(!data.contains("fake-marker") && !data.contains("password"));
        self.snapshots.borrow_mut().push(serde_json::from_str(&data).unwrap());
        if password.as_deref() == Some("fake-marker-rejected") {
            return Err("fake-marker: rejected".into());
        }
        self.secrets.set(id, password)
    }
}

#[test]
fn only_public_profiles_reach_staging_and_final_files_even_on_error() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let snapshots = RefCell::new(Vec::new());
    let store = StagingProbe {
        path: &path,
        secrets: SessionSecrets::default(),
        snapshots: &snapshots,
    };
    let mut registry = Registry::open(path.clone(), store).unwrap();
    let a = profile("a");
    let b = profile("b");
    registry.save(a.clone(), Some("fake-marker-初始\n\"".into())).unwrap();
    let first = fs::read(&path).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&first).unwrap(), json!([a]));
    let error = registry.save(b.clone(), Some("fake-marker-rejected".into())).unwrap_err();
    assert_eq!(error, "保存连接密码失败");
    assert_eq!(fs::read(&path).unwrap(), first);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    registry.update(a.clone(), Some("fake-marker-new".into())).unwrap();
    assert_eq!(fs::read(&path).unwrap(), first);
    assert_eq!(registry.resolve("a").unwrap().1.as_deref(), Some("fake-marker-new"));
    assert_eq!(open(&path).resolve("a").unwrap().1, None);
    registry.delete("a").unwrap();
    assert_eq!(*snapshots.borrow(), [json!([a]), json!([a, b]), json!([a]), json!([])]);
    assert_eq!(fs::read(&path).unwrap(), b"[]");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
