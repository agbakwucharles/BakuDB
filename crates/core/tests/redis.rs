mod common;
use bakudb_core::{
    config::{Profile, TlsConfig, TlsMode},
    error::Kind,
    model::Engine,
    redis_db::*,
    ssh::KnownHosts,
};
use common::*;

fn b(s: &str) -> Bin {
    Bin { v: s.into(), hex: false }
}
fn known() -> KnownHosts {
    KnownHosts { app_file: "/nonexistent".into(), user_file: None }
}
async fn open(p: Profile) -> RedisDb {
    RedisDb::connect(p, with_password(PASSWORD), known()).await.unwrap().0
}
fn plain(s: &Server) -> Profile {
    Profile {
        engine: Engine::Redis,
        port: s.port,
        host: "localhost".into(),
        tls: TlsConfig { mode: TlsMode::Prefer, ..Default::default() },
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn connects() {
    let Some(s) = redis() else { return };
    let e = RedisDb::connect(plain(s), Default::default(), known()).await.err().unwrap();
    assert_eq!(e.kind, Kind::NeedsSecret);
    let e = RedisDb::connect(plain(s), with_password("wrong"), known()).await.err().unwrap();
    assert_eq!(e.kind, Kind::Auth, "{e:?}");
    let (_, i) = RedisDb::connect(plain(s), with_password(PASSWORD), known()).await.unwrap();
    assert_eq!((i.mode.as_str(), i.role.as_str(), i.databases, i.encrypted), ("standalone", "master", Some(16), false));
    let sock = Profile { socket: Some(s.dir.join("s").display().to_string()), ..plain(s) };
    RedisDb::connect(sock, with_password(PASSWORD), known()).await.unwrap();
    // TLS
    let port = tls_proxy(&s.dir, s.port).await;
    let tls = |ca: &str, host: &str| Profile {
        port,
        host: host.into(),
        tls: TlsConfig { mode: TlsMode::Verify, ca_file: Some(s.dir.join(ca).display().to_string()), ..Default::default() },
        ..plain(s)
    };
    assert!(RedisDb::connect(tls("ca.pem", "localhost"), with_password(PASSWORD), known()).await.unwrap().1.encrypted);
    for p in [tls("ca-other.pem", "localhost"), tls("ca.pem", "127.0.0.1")] {
        assert_eq!(RedisDb::connect(p, with_password(PASSWORD), known()).await.err().unwrap().kind, Kind::Tls);
    }
    let wrong = Profile { port: s.port, connect_timeout_secs: 3, ..tls("ca.pem", "localhost") };
    assert!(RedisDb::connect(wrong, with_password(PASSWORD), known()).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn edits_every_type() {
    let Some(s) = redis() else { return };
    let r = open(plain(s)).await;
    let get = async |k: &str| r.get(1, &b(k), None, 100).await.unwrap();
    let ch = async |k: &str, c: Change| r.change(1, &b(k), &c).await;

    ch("s", Change::SetString { value: b("one"), create: true }).await.unwrap();
    assert_eq!(ch("s", Change::SetString { value: b("x"), create: true }).await.unwrap_err().kind, Kind::Conflict);
    ch("s", Change::Expire { ttl_ms: Some(60_000) }).await.unwrap();
    ch("s", Change::SetString { value: Bin { v: "00ff".into(), hex: true }, create: false }).await.unwrap();
    let v = get("s").await;
    assert_eq!(v.text, Some(Bin { v: "00ff".into(), hex: true }));
    assert!(v.ttl_ms.unwrap() > 50_000, "the time to live is kept");
    ch("s", Change::Expire { ttl_ms: None }).await.unwrap();
    assert_eq!(get("s").await.ttl_ms, None);
    assert_eq!(ch("gone", Change::SetString { value: b("x"), create: false }).await.unwrap_err().kind, Kind::NotFound);

    ch("h", Change::HashSet { field: b("f"), value: b("1"), create: true }).await.unwrap();
    ch("h", Change::HashSet { field: b("g"), value: b("2"), create: false }).await.unwrap();
    ch("h", Change::HashDelete { field: b("f") }).await.unwrap();
    assert_eq!(ch("h", Change::HashDelete { field: b("f") }).await.unwrap_err().kind, Kind::Conflict);
    let v = get("h").await;
    assert_eq!((v.length, v.entries[0].name.clone(), v.entries[0].value.clone()), (1, Some(b("g")), b("2")));

    ch("l", Change::ListPush { value: b("b"), front: false, create: true }).await.unwrap();
    ch("l", Change::ListPush { value: b("a"), front: true, create: false }).await.unwrap();
    ch("l", Change::ListPush { value: b("a"), front: false, create: false }).await.unwrap();
    ch("l", Change::ListSet { index: 1, expected: b("b"), value: b("B") }).await.unwrap();
    assert_eq!(ch("l", Change::ListSet { index: 1, expected: b("b"), value: b("x") }).await.unwrap_err().kind, Kind::Conflict);
    ch("l", Change::ListDelete { index: 2, expected: b("a") }).await.unwrap();
    assert_eq!(
        get("l").await.entries.iter().map(|e| e.value.v.clone()).collect::<Vec<_>>(),
        ["a", "B"],
        "the right one of two equal entries"
    );

    ch("set", Change::SetAdd { member: b("m"), create: true }).await.unwrap();
    ch("z", Change::SortedAdd { member: b("m"), score: "1.5".into(), create: true }).await.unwrap();
    assert!(ch("z", Change::SortedAdd { member: b("m"), score: "abc".into(), create: false }).await.is_err());
    assert_eq!(get("z").await.entries[0].name, Some(b("1.5")));
    ch("x", Change::StreamAdd { fields: vec![(b("a"), b("1"))], create: true }).await.unwrap();
    ch("x", Change::StreamAdd { fields: vec![(b("a"), b("2"))], create: false }).await.unwrap();
    let v = get("x").await;
    assert_eq!((v.length, v.entries[0].value.v.as_str()), (2, "a: 2"));
    ch("x", Change::StreamDelete { id: v.entries[0].name.clone().unwrap().v }).await.unwrap();
    assert_eq!(get("x").await.length, 1);

    assert_eq!(ch("s", Change::Rename { to: b("h") }).await.unwrap_err().kind, Kind::Conflict, "nothing is overwritten");
    ch("s", Change::Rename { to: b("s2") }).await.unwrap();
    ch("s2", Change::Delete).await.unwrap();
    assert_eq!(r.get(1, &b("s2"), None, 1).await.unwrap_err().kind, Kind::NotFound);

    let ro = open(Profile { read_only: true, ..plain(s) }).await;
    assert_eq!(ro.change(1, &b("h"), &Change::Delete).await.unwrap_err().kind, Kind::ReadOnly);
    for (c, ok) in [
        ("GET a", true),
        ("set a 1", false),
        ("CONFIG SET maxmemory 0", false),
        ("info server", true),
        ("eval \"return 1\" 0", false),
        ("nonsense", false),
        ("FLUSHALL", false),
    ] {
        let e = ro.command(0, c).await;
        assert_eq!(e.is_ok(), ok, "{c} {e:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn browses_and_runs_commands() {
    let Some(s) = redis() else { return };
    let r = open(plain(s)).await;
    r.command(2, "eval \"for i=1,20000 do redis.call('set','k:'..i,i) end redis.call('rpush','big',unpack(redis.call('keys','k:1*'),1,3000)) return 1\" 0").await.unwrap();
    let (mut seen, mut cursor, mut pages) = (std::collections::HashSet::new(), String::new(), 0);
    loop {
        let p = r.scan(2, "k:*", "", &cursor, 1000).await.unwrap();
        seen.extend(p.keys.into_iter().map(|k| k.key.v));
        (cursor, pages) = (p.cursor, pages + 1);
        if cursor == "0" {
            break;
        }
    }
    assert_eq!(seen.len(), 20_000);
    assert!(pages > 5);
    let lists = r.scan(2, "", "list", "", 10).await.unwrap();
    assert_eq!((lists.keys.len(), lists.keys[0].kind.as_str()), (1, "list"));
    let one = r.get(2, &b("big"), None, 1000).await.unwrap();
    assert_eq!((one.entries.len(), one.length), (1000, 3000));
    let two = r.get(2, &b("big"), one.next.as_deref(), 2500).await.unwrap();
    assert_eq!((two.entries.len(), two.entries[0].name.clone(), two.next), (2000, Some(b("1000")), None));

    r.command(0, "HSET \"my hash\" a 1 b \"x\\ny\"").await.unwrap();
    assert_eq!(r.command(0, "HGETALL \"my hash\"").await.unwrap(), "1) \"a\"\n2) \"1\"\n3) \"b\"\n4) \"x\\ny\"");
    assert_eq!(r.command(0, "HGET").await.unwrap_err().kind, Kind::Database);
    assert_eq!(r.command(0, "monitor").await.unwrap_err().kind, Kind::Unsupported);
    assert!(r.check("flushall").await.unwrap().warning.is_some());
    assert!(!r.check("client list").await.unwrap().writes);
    let m = r.metrics().await.unwrap();
    assert!(m.iter().find(|m| m.key == "keys").unwrap().value.unwrap() >= 20_000.0);
    // The connection is lost, and the next command opens a new one.
    r.command(0, "CLIENT KILL TYPE normal SKIPME yes").await.unwrap();
    let first = r.scan(2, "", "", "", 1).await;
    assert!(first.is_ok() || first.unwrap_err().kind == Kind::ConnectionLost);
    r.scan(2, "", "", "", 1).await.unwrap();
}
