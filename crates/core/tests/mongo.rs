mod common;
use bakudb_core::{
    config::{Profile, TlsConfig, TlsMode},
    error::Kind,
    manager::Secrets,
    model::Engine,
    mongo::*,
    redis_db::with_password,
    ssh::KnownHosts,
};
use common::*;
use std::sync::Arc;

fn profile_for(s: &Server) -> Profile {
    Profile {
        engine: Engine::Mongodb,
        host: "localhost".into(),
        port: s.port,
        username: "root".into(),
        connect_timeout_secs: 10,
        tls: TlsConfig { mode: TlsMode::Disable, ..Default::default() },
        ..Default::default()
    }
}
async fn connect(p: Profile, s: Secrets) -> bakudb_core::error::Result<(MongoDb, MongoInfo)> {
    MongoDb::connect(p, s, KnownHosts { app_file: "/nonexistent".into(), user_file: None }).await
}
/// The first user is created while the server still trusts local connections.
async fn server() -> Option<&'static Server> {
    let s = mongo()?;
    static ONCE: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
    ONCE.get_or_init(async || {
        use mongodb::bson::doc;
        let c = mongodb::Client::with_uri_str(format!("mongodb://127.0.0.1:{}/?directConnection=true", s.port)).await.unwrap();
        c.database("admin").run_command(doc! { "createUser": "root", "pwd": PASSWORD, "roles": ["root"] }).await.unwrap();
    })
    .await;
    Some(s)
}

#[tokio::test(flavor = "multi_thread")]
async fn connects() {
    let Some(s) = server().await else { return };
    let (_, i) = connect(profile_for(s), with_password(PASSWORD)).await.unwrap();
    assert!(!i.encrypted && i.topology == "standalone" && i.version.starts_with(char::is_numeric));
    assert_eq!(connect(profile_for(s), Secrets::default()).await.err().unwrap().kind, Kind::NeedsSecret);
    assert_eq!(connect(profile_for(s), with_password("wrong")).await.err().unwrap().kind, Kind::Auth);
    // The server for macOS cannot import the test certificate, so TLS ends in front of it.
    let port = tls_proxy(&s.dir, s.port).await;
    let tls = |ca: &str, host: &str| Profile {
        port,
        host: host.into(),
        connect_timeout_secs: 2,
        tls: TlsConfig { mode: TlsMode::Verify, ca_file: Some(s.dir.join(ca).display().to_string()), ..Default::default() },
        ..profile_for(s)
    };
    assert!(connect(tls("ca.pem", "localhost"), with_password(PASSWORD)).await.unwrap().1.encrypted);
    for p in [tls("ca-other.pem", "localhost"), tls("ca.pem", "127.0.0.1")] {
        let e = connect(p, with_password(PASSWORD)).await.err().unwrap();
        assert_eq!(e.kind, Kind::Tls, "{e:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn documents() {
    let Some(s) = server().await else { return };
    let (m, _) = connect(profile_for(s), with_password(PASSWORD)).await.unwrap();
    let ch = async |c: MongoChange| m.change("app", "people", &c).await;
    let doc = r#"{"_id":{"$oid":"65f000000000000000000001"},"name":"a","n":{"$numberLong":"9007199254740993"},"price":{"$numberDecimal":"0.10"},"at":{"$date":"2024-02-29T10:00:00Z"},"odd.name":[1,{"x":null}],"nan":{"$numberDouble":"NaN"}}"#;
    let r = ch(MongoChange::Insert { text: doc.into() }).await.unwrap();
    assert_eq!(r.id.as_deref(), Some(r#"{"$oid":"65f000000000000000000001"}"#));
    let find = async |f: &str| m.find("app", "people", &Find { filter: f.into(), limit: 10, ..Default::default() }, "t").await.unwrap();
    let got = find("").await.docs.remove(0);
    let compact = |t: &str| serde_json::from_str::<serde_json::Value>(t).unwrap().to_string();
    assert_eq!(compact(&got), doc, "every type survives");
    // An edit of one field keeps the types of the others.
    let new = got.replace("\"a\"", "\"b\"");
    ch(MongoChange::Replace { original: got.clone(), text: new.clone() }).await.unwrap();
    assert_eq!(compact(&find("{\"name\": \"b\"}").await.docs[0]), compact(&new));
    assert_eq!(
        ch(MongoChange::Replace { original: got.clone(), text: new.clone() }).await.unwrap_err().kind,
        Kind::Conflict,
        "the original is outdated"
    );
    assert_eq!(ch(MongoChange::Delete { original: got }).await.unwrap_err().kind, Kind::Conflict);
    assert_eq!(ch(MongoChange::Replace { original: new.clone(), text: "{\"_id\": 1}".into() }).await.unwrap_err().kind, Kind::Invalid);
    assert_eq!(ch(MongoChange::Delete { original: new }).await.unwrap().count, 1);

    let many: Vec<String> = (0..50).map(|i| format!("{{\"_id\": {i}, \"g\": {}}}", i % 5)).collect();
    assert_eq!(ch(MongoChange::Insert { text: format!("[{}]", many.join(",")) }).await.unwrap().count, 50);
    let f = Find { sort: "{\"_id\": -1}".into(), projection: "{\"g\": 0}".into(), limit: 20, skip: 40, ..Default::default() };
    let p = m.find("app", "people", &f, "t").await.unwrap();
    assert_eq!((p.docs.len(), p.has_more, compact(&p.docs[0])), (10, false, "{\"_id\":9}".into()));
    assert!(find("").await.has_more);
    assert_eq!(m.count("app", "people", "{\"g\": 1}", "t").await.unwrap(), 10);
    let a =
        m.aggregate("app", "people", r#"[{"$group": {"_id": "$g", "n": {"$sum": 1}}}, {"$sort": {"_id": 1}}]"#, 100, "t").await.unwrap();
    assert_eq!((a.docs.len(), compact(&a.docs[0])), (5, "{\"_id\":0,\"n\":10}".into()));
    ch(MongoChange::CreateIndex { keys: "{\"g\": 1}".into(), options: "{\"name\": \"by_g\", \"unique\": false}".into() }).await.unwrap();
    assert_eq!(m.indexes("app", "people").await.unwrap().len(), 2);
    assert!(
        m.explain("app", "people", &Find { filter: "{\"g\": 1}".into(), limit: 5, ..Default::default() }, None, true)
            .await
            .unwrap()
            .contains("IXSCAN")
    );
    ch(MongoChange::DropIndex { name: "by_g".into() }).await.unwrap();
    assert_eq!(ch(MongoChange::DeleteMany { filter: "{\"g\": 1}".into() }).await.unwrap().count, 10);
    m.change("app", "empty", &MongoChange::CreateCollection).await.unwrap();
    assert_eq!(m.collections("app").await.unwrap().iter().map(|c| c.name.clone()).collect::<Vec<_>>(), ["empty", "people"]);
    assert!(m.stats("app", "people").await.unwrap().contains(&("documents".into(), Some(40))));
    assert!(m.metrics().await.unwrap().iter().all(|m| m.value.is_some()));

    let (ro, _) = connect(Profile { read_only: true, ..profile_for(s) }, with_password(PASSWORD)).await.unwrap();
    assert_eq!(ro.change("app", "people", &MongoChange::DropCollection).await.unwrap_err().kind, Kind::ReadOnly);
    assert_eq!(ro.aggregate("app", "people", "[{\"$out\": \"x\"}]", 1, "t").await.unwrap_err().kind, Kind::ReadOnly);
    assert_eq!(ro.console("app", "{\"drop\": \"people\"}").await.unwrap_err().kind, Kind::ReadOnly);
    assert!(ro.console("app", "{\"count\": \"people\"}").await.unwrap().contains("40"));
    ch(MongoChange::DropCollection).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn stops_queries() {
    let Some(s) = server().await else { return };
    let (m, _) = connect(profile_for(s), with_password(PASSWORD)).await.unwrap();
    let m = Arc::new(m);
    let many: Vec<String> = (0..300).map(|i| format!("{{\"_id\": {i}}}")).collect();
    m.change("slow", "c", &MongoChange::Insert { text: format!("[{}]", many.join(",")) }).await.unwrap();
    // Compares every document with every other one, three levels deep.
    let level = |least: i64, inner: &str| {
        format!(
            r#"{{"$lookup":{{"from":"c","let":{{"v":"$_id"}},"pipeline":[{{"$match":{{"$expr":{{"$gt":[{{"$add":["$_id","$$v"]}},{least}]}}}}}}{inner}],"as":"x"}}}}"#
        )
    };
    let slow = format!("[{}]", level(-1, &format!(",{}", level(-1, &format!(",{}", level(1000, ""))))));
    let slow = slow.as_str();
    let run = tokio::spawn({
        let (m, slow) = (m.clone(), slow.to_string());
        async move { m.aggregate("slow", "c", &slow, 10, "tag-1").await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(!run.is_finished());
    m.cancel("tag-1").await.unwrap();
    assert_eq!(run.await.unwrap().unwrap_err().kind, Kind::Cancelled);
    let (limited, _) = connect(Profile { query_timeout_secs: 1, ..profile_for(s) }, with_password(PASSWORD)).await.unwrap();
    assert_eq!(limited.aggregate("slow", "c", slow, 10, "tag-2").await.unwrap_err().kind, Kind::Timeout);
}
