//! Exercise the official client's real socket and BSON path against a disposable
//! loopback fixture. No server installation, account, or external network needed.
use db_core::{MongoOperation, Profile, Request, Response};
use mongodb::bson::{doc, Document};
use serde_json::json;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    thread,
    time::Duration,
};

fn reply(cmd: &Document) -> Document {
    let batch = |ns: &str, docs: Vec<Document>| {
        doc! {
            "ok":1.0, "cursor":{"id":0_i64,"ns":ns,"firstBatch":docs}
        }
    };
    match cmd.keys().next().unwrap().to_lowercase().as_str() {
        "hello" | "ismaster" => doc! {
            "ok":1.0,"isWritablePrimary":true,"ismaster":true, "minWireVersion":0,
            "maxWireVersion":21, "maxBsonObjectSize":16777216, "maxMessageSizeBytes":48000000,
            "maxWriteBatchSize":100000, "logicalSessionTimeoutMinutes":30
        },
        "serverstatus"=>doc!{"ok":1.0,"connections":{"current":8},"mem":{"resident":128},"opcounters":{"query":9223372036854775000_i64}},
        "currentop"=>doc!{"ok":1.0,"inprog":[{"opid":77,"active":true,"waitingForLock":true,"secs_running":8_i64,
            "op":"query","ns":"shop.orders","command":{"filter":"omitted-filter"}}]},
        "listdatabases" => doc! {"ok":1.0,"databases":[{"name":"shop"}]},
        "listcollections" => batch("shop.$cmd.listCollections", vec![doc! {"name":"orders"}]),
        "collstats" => doc! {"ok":1.0,"count":120,"size":4096,"nindexes":1},
        "listindexes" => batch(
            "shop.orders",
            vec![doc! {
                "name":"expiry","key":{"created":1},"expireAfterSeconds":60i64,"unique":true
            }],
        ),
        "find" => batch("shop.orders", vec![doc! {"amount":35}, doc! {"amount":24}]),
        "aggregate" => batch("shop.orders", vec![doc! {"total":120}]),
        _ => doc! {"ok":0.0,"code":13,"errmsg":"server-marker"},
    }
}

fn serve(mut stream: TcpStream, log: mpsc::Sender<Document>) {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut header = [0u8; 21];
    while stream.read_exact(&mut header).is_ok() {
        let size = i32::from_le_bytes(header[..4].try_into().unwrap());
        assert!((26..65536).contains(&size));
        let mut bytes = vec![0u8; size as usize - header.len()];
        stream.read_exact(&mut bytes).unwrap();
        let request = Document::from_reader(&bytes[..]).unwrap();
        let response = mongodb::bson::to_vec(&reply(&request)).unwrap();
        if log.send(request).is_err() {
            return;
        }
        let mut msg = Vec::from(((response.len() + 21) as i32).to_le_bytes());
        msg.extend_from_slice(&42i32.to_le_bytes());
        msg.extend_from_slice(&header[4..8]);
        msg.extend_from_slice(&2013i32.to_le_bytes());
        msg.extend_from_slice(&[0; 5]);
        msg.extend(response);
        if stream.write_all(&msg).is_err() {
            return;
        }
    }
}

#[test]
fn official_client_catalog_and_query_commands() {
    let socket = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = socket.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    let (stop, signal) = mpsc::channel::<()>();
    socket.set_nonblocking(true).unwrap();
    let listener = thread::spawn(move || {
        while let Err(mpsc::RecvTimeoutError::Timeout) =
            signal.recv_timeout(Duration::from_millis(5))
        {
            if let Ok((stream, _)) = socket.accept() {
                stream.set_nonblocking(false).unwrap();
                let tx = tx.clone();
                thread::spawn(move || serve(stream, tx));
            }
        }
    });
    let profile: Profile = serde_json::from_value(json!({
        "id":"local","name":"local","driver":"mongodb","host":"127.0.0.1",
        "user":"","port":port,"database":"shop","tls":false,"timeout_ms":4000
    }))
    .unwrap();
    let run = |request| db_drivers::run(&profile, None, "shop", request).unwrap();
    assert!(matches!(run(Request::Databases),Response::Databases(names) if names==["shop"]));
    let query = |operation| {
        run(Request::Mongo {
            database: "shop".into(),
            operation,
        })
    };
    assert!(
        matches!(query(MongoOperation::Collections),Response::MongoCollections(rows) if rows[0].count==Some(120))
    );
    assert!(
        matches!(query(MongoOperation::Stats{collection:"orders".into()}),Response::MongoStats(row) if row.size==Some(4096))
    );
    assert!(
        matches!(query(MongoOperation::Indexes{collection:"orders".into()}),Response::MongoIndexes(rows) if rows[0].unique && rows[0].ttl_seconds==Some(60))
    );
    let found = query(MongoOperation::Find {
        collection: "orders".into(),
        filter: json!({"amount":{"$gt":12}}),
        sort: json!({"amount":-1}),
        projection: json!({"amount":1}),
        skip: 20,
        limit: 1,
    });
    assert!(
        matches!(found,Response::MongoDocuments(page) if page.has_more && page.documents.len()==1 && page.documents[0].value["amount"]==35)
    );
    let grouped = query(MongoOperation::Aggregate {
        collection: "orders".into(),
        pipeline: json!([{"$count":"total"}]),
        skip: 0,
        limit: 5,
    });
    assert!(
        matches!(grouped,Response::MongoDocuments(page) if !page.has_more && page.documents[0].value["total"]==120)
    );
    let Response::Monitor(report) = run(Request::Monitor) else {panic!()};
    assert_eq!(report.sessions.rows[0][0].as_deref(),Some("77"));
    assert_eq!(report.locks.rows.len(),1);
    assert_eq!(report.queries.as_deref(),Some("9223372036854775000"));
    assert!(!serde_json::to_string(&report).unwrap().contains("omitted-filter"));
    drop(stop);
    listener.join().unwrap();
    let requests: Vec<_> = rx.try_iter().collect();
    let find = requests.iter().find(|r| r.contains_key("find")).unwrap();
    assert_eq!(find.get_str("$db").unwrap(), "shop");
    assert_eq!(
        find.get_document("filter").unwrap(),
        &doc! {"amount":{"$gt":12}}
    );
    assert_eq!(find.get_document("projection").unwrap(), &doc! {"amount":1});
    assert_eq!(find.get_document("sort").unwrap(), &doc! {"amount":-1});
    assert_eq!(find.get_i64("skip").unwrap(), 20);
    assert_eq!(find.get_i64("limit").unwrap(), 2);
    let aggregate = requests
        .iter()
        .find(|r| r.contains_key("aggregate"))
        .unwrap();
    assert_eq!(
        aggregate.get_array("pipeline").unwrap(),
        doc! {"p":[{"$count":"total"},{"$limit":6i64}]}
            .get_array("p")
            .unwrap()
    );
}
