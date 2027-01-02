use db_core::{Driver, Profile, Registry, SecretStore, SessionSecrets};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    fs,
    path::Path,
    sync::{Barrier, Mutex},
    thread,
};
use tempfile::tempdir;

fn profile(id: &str) -> Profile {
    Profile {
        id: id.into(),
        name: "同名连接".into(),
        driver: Driver::Mysql,
        host: "sample.invalid".into(),
        port: 3306,
        user: "fixture".into(),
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

fn rejected_file(path: &Path, bytes: &[u8], reason: &str) {
    fs::write(path, bytes).unwrap();
    let error = Registry::open(path.to_owned(), SessionSecrets::default())
        .err()
        .expect("invalid registry accepted");
    assert!(error.contains(reason), "expected {reason}, got {error}");
    assert!(!error.contains("fixture-secret"));
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn duplicate_ids_in_a_file_are_ambiguous_even_for_identical_profiles() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let first = profile("a");
    let mut last = first.clone();
    for host in ["sample.invalid", "other.invalid"] {
        last.host = host.into();
        let bytes = serde_json::to_vec(&[&first, &profile("b"), &last]).unwrap();
        rejected_file(&path, &bytes, "重复");
    }
}

#[test]
fn same_names_are_independent_and_save_replaces_in_place() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("nested/connections.json");
    let mut registry = open(&path);
    assert!(registry.list().is_empty());
    assert!(!path.exists());
    let mut expected = [profile("b"), profile("A"), profile("a")];
    for p in &expected {
        registry.save(p.clone(), Some(format!("fake-{}", p.id))).unwrap();
    }
    assert_eq!(open(&path).list(), &expected);
    expected[1].name = "新名称".into();
    expected[1].database = "catalog".into();
    registry.save(expected[1].clone(), None).unwrap();
    assert_eq!(registry.list(), &expected);
    assert_eq!(open(&path).list(), &expected);
    for p in &expected {
        assert_eq!(registry.resolve(&p.id).unwrap(), (p.clone(), Some(format!("fake-{}", p.id))));
    }
    registry.delete("A").unwrap();
    assert_eq!(registry.list(), &[profile("b"), profile("a")]);
    assert_eq!(registry.resolve("A").unwrap_err(), "连接不存在");
    registry.save(profile("A"), None).unwrap();
    assert_eq!(registry.resolve("A").unwrap().1, None);
    assert_eq!(open(&path).list(), &[profile("b"), profile("a"), profile("A")]);
}

#[test]
fn invalid_fields_fail_on_save_and_open_without_changing_the_good_entry() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let mut registry = open(&path);
    let good = profile("keep");
    registry.save(good.clone(), Some("fake-original".into())).unwrap();
    let before = fs::read(&path).unwrap();
    for (field, value, reason) in [
        ("id", json!(""), "ID"),
        ("id", json!(" \t"), "ID"),
        ("name", json!(""), "名称"),
        ("name", json!("\u{3000}\n"), "名称"),
        ("host", json!(" "), "主机"),
        ("host", json!("fixture-secret@sample.invalid"), "主机"),
        ("host", json!("sample.invalid/path"), "主机"),
        ("user", json!("\t"), "用户名"),
        ("port", json!(0), "端口"),
    ] {
        let mut bad = json!(good);
        bad[field] = value;
        let rejected = serde_json::from_value(bad.clone()).unwrap();
        let error = registry.save(rejected, Some("fake-replacement".into())).unwrap_err();
        assert!(error.contains(reason));
        assert!(!error.contains("fixture-secret"));
        assert_eq!(registry.resolve("keep").unwrap(), (good.clone(), Some("fake-original".into())));
        assert_eq!(fs::read(&path).unwrap(), before);
        rejected_file(&dir.path().join("bad.json"), &serde_json::to_vec(&[bad]).unwrap(), reason);
    }
}

#[test]
fn network_port_boundaries_and_sqlite_file_rules_round_trip() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let mut registry = open(&path);
    for driver in [Driver::Mysql, Driver::Postgres] {
        let mut p = profile("n");
        p.driver = driver;
        p.port = 0;
        assert!(registry.save(p.clone(), None).unwrap_err().contains("65535"));
        for port in [1, u16::MAX] {
            p.port = port;
            registry.save(p.clone(), None).unwrap();
            assert_eq!(open(&path).resolve("n").unwrap().0, p);
        }
    }
    let mut sqlite = profile("file");
    sqlite.driver = Driver::Sqlite;
    sqlite.host.clear();
    sqlite.user.clear();
    sqlite.port = 0;
    for invalid in ["", "  ", ":memory:"] {
        sqlite.database = invalid.into();
        assert!(registry.save(sqlite.clone(), None).unwrap_err().contains("SQLite"));
        rejected_file(
            &dir.path().join("bad.json"),
            &serde_json::to_vec(&[&sqlite]).unwrap(),
            "SQLite",
        );
    }
    sqlite.database = "fixture.db".into();
    for port in [0, 12345] {
        sqlite.port = port;
        registry.save(sqlite.clone(), None).unwrap();
        assert_eq!(open(&path).resolve("file").unwrap().0, sqlite);
    }
}

#[test]
fn out_of_range_ports_and_unknown_drivers_report_the_field_without_echoing_values() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    for (field, value, reason) in [
        ("port", json!(-1), "端口"),
        ("port", json!(65536), "端口"),
        ("port", json!(u64::MAX), "端口"),
        ("port", json!(3.5), "端口"),
        ("port", json!("3306"), "端口"),
        ("port", Value::Null, "端口"),
        ("driver", json!("tidb"), "驱动"),
        ("driver", json!("MYSQL"), "驱动"),
        ("driver", json!("fixture-secret"), "驱动"),
        ("driver", Value::Null, "驱动"),
        ("driver", json!({"mysql": null}), "驱动"),
    ] {
        let mut bad = json!(profile("bad"));
        bad[field] = value;
        let bytes = serde_json::to_vec(&json!([profile("good"), bad])).unwrap();
        rejected_file(&path, &bytes, reason);
    }
    for (field, reason) in [("port", "端口"), ("driver", "驱动")] {
        let mut bad = json!(profile("bad"));
        bad.as_object_mut().unwrap().remove(field);
        rejected_file(&path, &serde_json::to_vec(&[bad]).unwrap(), reason);
    }
}

#[test]
fn unknown_extensions_are_ignored_but_inline_password_fields_are_rejected() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let p = profile("a");
    let mut extended = json!(p);
    extended["future"] = json!({"label": "example"});
    fs::write(&path, serde_json::to_vec(&[&extended]).unwrap()).unwrap();
    let mut registry = open(&path);
    assert_eq!(registry.resolve("a").unwrap(), (p.clone(), None));
    registry.save(p.clone(), None).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap(), json!([p]));

    extended["PassWord"] = json!("fixture-secret");
    rejected_file(&path, &serde_json::to_vec(&[extended]).unwrap(), "密码");
}

#[test]
fn malformed_files_are_never_treated_as_an_empty_registry_or_rewritten() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let valid = serde_json::to_string(&profile("a")).unwrap();
    let duplicate_key = valid.replacen('{', r#"{"id":"other","#, 1);
    let with_password = valid.replacen('{', r#"{"password":"fixture-secret","#, 1);
    let invalid_type = valid.replace("true", r#""fixture-secret""#);
    for bytes in [
        b"".as_slice(),
        b"[\xff]",
        b"[{",
        b"[] trailing",
        b"{}",
        b"null",
        b"[{}]",
        br#"[["a","name","mysql","sample.invalid",3306,"user","",true]]"#,
        format!("[{valid},null]").as_bytes(),
        format!("[{duplicate_key}]").as_bytes(),
        format!("[{with_password}]").as_bytes(),
        format!("[{invalid_type}]").as_bytes(),
    ] {
        rejected_file(&path, bytes, "连接文件格式错误");
    }
    assert!(Registry::open(dir.path().to_owned(), SessionSecrets::default()).is_err());
}

#[test]
fn missing_ids_cannot_be_resolved_deleted_or_updated() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let mut registry = open(&path);
    let missing = profile("gone");
    assert_eq!(registry.delete("gone").unwrap_err(), "连接不存在");
    assert_eq!(registry.update(missing.clone(), None).unwrap_err(), "连接不存在");
    assert!(!path.exists());

    registry.save(profile("keep"), Some("fake-keep".into())).unwrap();
    registry.save(missing.clone(), Some("fake-gone".into())).unwrap();
    registry.delete("gone").unwrap();
    let before = fs::read(&path).unwrap();
    assert_eq!(registry.resolve("gone").unwrap_err(), "连接不存在");
    assert_eq!(registry.delete("gone").unwrap_err(), "连接不存在");
    let error = registry.update(missing, Some("fake-new".into())).unwrap_err();
    assert_eq!(error, "连接不存在");
    assert_eq!(registry.list(), &[profile("keep")]);
    assert_eq!(registry.resolve("keep").unwrap().1.as_deref(), Some("fake-keep"));
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn password_only_edits_never_change_the_public_snapshot_or_json() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let mut registry = open(&path);
    let p = profile("a");
    let expected = json!([{
        "id": "a", "name": "同名连接", "driver": "mysql", "host": "sample.invalid",
        "port": 3306, "user": "fixture", "database": "", "tls": true
    }]);
    registry.save(p.clone(), Some("fixture-secret-initial".into())).unwrap();
    let first = fs::read(&path).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&first).unwrap(), expected);
    for (input, resolved) in [
        (None, Some("fixture-secret-initial")),
        (Some("fixture-secret-new"), Some("fixture-secret-new")),
        (Some(""), None),
        (None, None),
    ] {
        registry.update(p.clone(), input.map(str::to_owned)).unwrap();
        assert_eq!(registry.resolve("a").unwrap().1.as_deref(), resolved);
        assert_eq!(serde_json::to_value(registry.list()).unwrap(), expected);
        assert_eq!(fs::read(&path).unwrap(), first);
        assert_eq!(open(&path).resolve("a").unwrap(), (p.clone(), None));
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn every_endpoint_change_forgets_the_previous_password_unless_replaced() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let mut registry = open(&path);
    let initial = profile("a");
    for changed in [
        Profile { driver: Driver::Postgres, ..initial.clone() },
        Profile { host: "new.invalid".into(), ..initial.clone() },
        Profile { port: 3307, ..initial.clone() },
        Profile { user: "other".into(), ..initial.clone() },
        Profile { tls: false, ..initial.clone() },
    ] {
        registry.save(initial.clone(), Some("fake-old".into())).unwrap();
        registry.update(changed.clone(), None).unwrap();
        assert_eq!(registry.resolve("a").unwrap(), (changed.clone(), None));
        registry.update(initial.clone(), None).unwrap();
        assert_eq!(registry.resolve("a").unwrap().1, None);
        registry.update(changed.clone(), Some("fake-new".into())).unwrap();
        assert_eq!(registry.resolve("a").unwrap(), (changed, Some("fake-new".into())));
    }
}

#[test]
fn failed_file_replacement_keeps_the_previous_profile_and_password() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let mut registry = open(&path);
    registry.save(profile("a"), Some("fake-first".into())).unwrap();
    // A directory at the destination forces the final rename to fail, even as root.
    fs::rename(&path, dir.path().join("original.json")).unwrap();
    fs::create_dir(&path).unwrap();
    let mut changed = profile("a");
    changed.host = "changed.invalid".into();
    assert!(registry.update(changed, Some("fake-new".into())).is_err());
    assert!(registry.delete("a").is_err());
    assert_eq!(registry.resolve("a").unwrap(), (profile("a"), Some("fake-first".into())));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[derive(Clone, Copy, Default)]
enum Fault {
    #[default]
    None,
    Read,
    Write,
    SecondWrite,
}

#[derive(Default)]
struct TestSecrets {
    inner: RefCell<SessionSecrets>,
    fault: Cell<Fault>,
}

impl SecretStore for &TestSecrets {
    fn get(&self, id: &str) -> db_core::Result<Option<String>> {
        if matches!(self.fault.get(), Fault::Read) {
            return Err("fixture-secret-read-error".into());
        }
        self.inner.borrow().get(id)
    }

    fn set(&mut self, id: &str, password: Option<String>) -> db_core::Result<()> {
        match self.fault.get() {
            Fault::Write => return Err("fixture-secret-store-error".into()),
            Fault::SecondWrite => self.fault.set(Fault::Write),
            _ => {}
        }
        self.inner.borrow_mut().set(id, password)
    }
}

#[test]
fn new_ids_discard_orphans_and_deletion_removes_the_secret_from_the_store() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let store = TestSecrets::default();
    store.inner.borrow_mut().set("a", Some("fake-orphan".into())).unwrap();
    let mut registry = Registry::open(path.clone(), &store).unwrap();
    registry.save(profile("a"), None).unwrap();
    assert_eq!(registry.resolve("a").unwrap().1, None);
    registry.update(profile("a"), Some("fake-new".into())).unwrap();
    assert_eq!(store.inner.borrow().get("a").unwrap().as_deref(), Some("fake-new"));
    registry.delete("a").unwrap();
    assert_eq!(store.inner.borrow().get("a").unwrap(), None);
    assert!(open(&path).list().is_empty());
}

#[test]
fn failed_secret_write_does_not_pair_an_old_password_with_a_new_host() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let store = TestSecrets::default();
    let mut registry = Registry::open(path.clone(), &store).unwrap();
    registry.save(profile("a"), Some("fake-first".into())).unwrap();
    let before = fs::read(&path).unwrap();
    store.fault.set(Fault::Write);
    let mut changed = profile("a");
    changed.host = "changed.invalid".into();
    let error = registry.update(changed, None).unwrap_err();
    assert_eq!(registry.resolve("a").unwrap(), (profile("a"), Some("fake-first".into())));
    assert!(!error.contains("fixture-secret"));
    assert!(registry.delete("a").is_err());
    assert!(registry.save(profile("b"), Some("fake-second".into())).is_err());
    assert_eq!(registry.list(), &[profile("a")]);
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn secret_read_failure_is_redacted_and_prevents_an_unrecoverable_change() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let store = TestSecrets::default();
    let mut registry = Registry::open(path.clone(), &store).unwrap();
    registry.save(profile("a"), Some("fake-first".into())).unwrap();
    let before = fs::read(&path).unwrap();
    store.fault.set(Fault::Read);
    assert_eq!(registry.resolve("missing").unwrap_err(), "连接不存在");
    for error in [
        registry.resolve("a").unwrap_err(),
        registry.update(profile("a"), Some("fake-second".into())).unwrap_err(),
        registry.delete("a").unwrap_err(),
    ] {
        assert!(error.contains("读取"));
        assert!(!error.contains("fixture-secret"));
    }
    store.fault.set(Fault::None);
    assert_eq!(registry.resolve("a").unwrap().1.as_deref(), Some("fake-first"));
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn failed_rollback_blocks_only_the_affected_id_until_an_explicit_password_change() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let store = TestSecrets::default();
    let mut registry = Registry::open(path.clone(), &store).unwrap();
    registry.save(profile("a"), Some("fake-first".into())).unwrap();
    registry.save(profile("b"), Some("fake-other".into())).unwrap();
    let original = dir.path().join("original.json");
    fs::rename(&path, &original).unwrap();
    fs::create_dir(&path).unwrap();
    store.fault.set(Fault::SecondWrite);
    let mut changed = profile("a");
    changed.host = "new.invalid".into();
    let error = registry.update(changed, Some("fake-new".into())).unwrap_err();
    assert!(error.contains("密码恢复失败"));
    assert!(registry.resolve("a").is_err());
    assert_eq!(registry.resolve("b").unwrap().1.as_deref(), Some("fake-other"));
    assert_eq!(open(&original).list(), registry.list());

    fs::remove_dir(&path).unwrap();
    fs::rename(original, &path).unwrap();
    store.fault.set(Fault::None);
    registry.update(profile("a"), None).unwrap();
    assert!(registry.resolve("a").is_err());
    registry.update(profile("a"), Some(String::new())).unwrap();
    assert_eq!(registry.resolve("a").unwrap(), (profile("a"), None));
}

#[test]
fn shared_registry_serializes_writes_and_stale_edits_cannot_undo_deletion() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("connections.json");
    let mut registry = open(&path);
    registry.save(profile("existing"), None).unwrap();
    let shared = Mutex::new(registry);
    let start = Barrier::new(2);
    thread::scope(|scope| {
        let writer = scope.spawn(|| {
            start.wait();
            let mut registry = shared.lock().unwrap();
            registry.save(profile("left"), Some("fake-left".into())).unwrap();
            let result = registry.update(profile("existing"), Some("fake-edit".into()));
            if let Err(error) = result {
                assert_eq!(error, "连接不存在");
            }
        });
        start.wait();
        {
            let mut registry = shared.lock().unwrap();
            registry.save(profile("right"), Some("fake-right".into())).unwrap();
            registry.delete("existing").unwrap();
        }
        writer.join().unwrap();
    });
    let registry = shared.into_inner().unwrap();
    assert_eq!(registry.list().len(), 2);
    for id in ["left", "right"] {
        assert_eq!(registry.resolve(id).unwrap(), (profile(id), Some(format!("fake-{id}"))));
    }
    assert_eq!(open(&path).list(), registry.list());
}

#[test]
fn redis_modes_round_trip_without_sharing_session_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("redis.json");
    let mut registry = db_core::Registry::open(path.clone(), db_core::SessionSecrets::default()).unwrap();
    let mut p = profile("cache");
    p.driver = db_core::Driver::Redis;
    p.redis = db_core::RedisMode::Cluster { nodes: vec!["node:7000".into()] };
    let secret = ["temporary", "fixture"].concat();
    registry.save(p.clone(), Some(secret.clone())).unwrap();
    assert!(!std::fs::read_to_string(&path).unwrap().contains(&secret));
    assert_eq!(db_core::Registry::open(path, db_core::SessionSecrets::default()).unwrap().list(), &[p.clone()]);
    p.redis = db_core::RedisMode::Sentinel { nodes: vec!["node:26379".into()], master: "cache".into() };
    registry.save(p, None).unwrap();
    assert!(registry.resolve("cache").unwrap().1.is_none());
}
