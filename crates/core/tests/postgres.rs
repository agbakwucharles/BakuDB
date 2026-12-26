mod common;

use bakudb_core::{
    adapter::*,
    config::TlsMode,
    data::{self, Browse, Edit, Filter, RowChange, Sort},
    ddl,
    error::Kind,
    model::*,
    pg,
};
use common::*;
use std::time::{Duration, Instant};

const E: Engine = Engine::Postgres;
const SCHEMA: &str = r#"
CREATE TYPE mood AS ENUM ('sad', 'it''s ok', 'happy');
CREATE DOMAIN positive AS int CHECK (value > 0);
CREATE TABLE "Users" (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, email varchar(200) NOT NULL UNIQUE, mood mood DEFAULT 'happy',
  tags text[], meta jsonb, raw bytea, uid uuid DEFAULT gen_random_uuid(), price numeric(30,10), born date, seen timestamptz(3) DEFAULT now(),
  active boolean DEFAULT true, f8 float8, code char(4), n positive, shout text GENERATED ALWAYS AS (upper(email)) STORED,
  CONSTRAINT price_ok CHECK (price >= 0));
CREATE TABLE orders (id int, line int, user_id bigint REFERENCES "Users" ON DELETE CASCADE, note text, PRIMARY KEY (id, line));
CREATE INDEX orders_note ON orders (lower(note)) WHERE note IS NOT NULL;
CREATE TABLE loose (a int, b json);
CREATE VIEW active_users AS SELECT id, email FROM "Users" WHERE active;
CREATE MATERIALIZED VIEW mv AS SELECT count(*) AS n FROM "Users";
CREATE FUNCTION add(a int, b int) RETURNS int LANGUAGE sql AS $$ SELECT a + b; $$;
CREATE FUNCTION add(a text) RETURNS text LANGUAGE sql AS $$ SELECT a; $$;
CREATE PROCEDURE p() LANGUAGE plpgsql AS $$ BEGIN RAISE NOTICE 'from p'; END $$;
CREATE FUNCTION trg() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$;
CREATE TRIGGER t BEFORE INSERT ON orders FOR EACH ROW EXECUTE FUNCTION trg();
CREATE SEQUENCE s INCREMENT 5;
COMMENT ON TABLE orders IS 'What they''ve bought';
COMMENT ON COLUMN orders.note IS 'Free text';
INSERT INTO "Users" (email, tags, meta, raw, price, born, f8, code, n)
  VALUES ('a@x.io', '{a,"b c"}', '{"k": [1, 2]}', '\xdeadbeef', 12345678901234567890.0123456789, '2024-02-29', 0.1, 'ab', 3), ('b@x.io', NULL, NULL, NULL, 0, NULL, 'NaN', NULL, NULL);
INSERT INTO orders VALUES (1, 1, 1, 'first'), (1, 2, 1, NULL), (2, 1, 2, '50% off');
"#;

fn edit(v: &[(&str, &str)]) -> std::collections::BTreeMap<String, Edit> {
    v.iter().map(|(k, v)| (k.to_string(), Edit::Text(v.to_string()))).collect()
}
fn texts(r: &Row) -> Vec<Option<&str>> {
    r.iter().map(Cell::text).collect()
}

#[tokio::test]
async fn logins_and_tls_checks() {
    let Some(s) = postgres() else { return };
    let a = adapter(E);
    let mut ok = a.connect(&target(profile(E, s, "postgres"))).await.unwrap();
    let info = a.info(&mut *ok).await.unwrap();
    assert_eq!((info.encrypted, info.superuser, info.default_schema.as_deref()), (Some(true), Some(true), Some("public")));
    assert!(info.notes.is_empty(), "{:?}", info.notes);

    let fails = async |f: &dyn Fn(&mut Target)| {
        let mut t = target(profile(E, s, "postgres"));
        f(&mut t);
        a.connect(&t).await.err().expect("must fail")
    };
    let e = fails(&|t| t.password = Some("wrong".to_string().into())).await;
    assert_eq!(e.kind, Kind::Auth);
    assert_eq!(fails(&|t| t.password = None).await.kind, Kind::NeedsSecret);
    assert_eq!(fails(&|t| t.profile.database = "nope".into()).await.kind, Kind::NotFound);
    // The test authority is unknown to this computer.
    let e = fails(&|t| t.profile.tls.ca_file = None).await;
    assert_eq!(e.kind, Kind::Tls, "{e:?}");
    assert!(e.hint.is_some());
    let other = s.dir.join("ca-other.pem").display().to_string();
    assert_eq!(fails(&|t| t.profile.tls.ca_file = Some(other.clone())).await.kind, Kind::Tls);
    // The certificate is for "localhost" only.
    assert_eq!(fails(&|t| t.profile.host = "127.0.0.1".into()).await.kind, Kind::Tls);
    let dead = free_port();
    assert_eq!(fails(&|t| t.profile.port = dead).await.kind, Kind::Network);

    for (mode, host, encrypted) in [
        (TlsMode::VerifyCa, "127.0.0.1", true),
        (TlsMode::Require, "127.0.0.1", true),
        (TlsMode::Prefer, "localhost", true),
        (TlsMode::Disable, "localhost", false),
    ] {
        let mut t = target(profile(E, s, "postgres"));
        (t.profile.tls.mode, t.profile.host) = (mode, host.into());
        let mut c = a.connect(&t).await.unwrap_or_else(|e| panic!("{mode:?}: {e:?}"));
        assert_eq!(a.info(&mut *c).await.unwrap().encrypted, Some(encrypted), "{mode:?}");
    }
    let mut t = target(profile(E, s, "postgres"));
    t.profile.socket = Some(s.dir.display().to_string());
    a.connect(&t).await.expect("Unix socket");
}

#[tokio::test]
async fn introspection() {
    let Some((_, mut s)) = pg_database("introspection").await else { return };
    let s = &mut *s;
    let a = adapter(E);
    script(E, s, SCHEMA).await;
    assert!(a.databases(s).await.unwrap().contains(&"introspection".to_string()));
    let schemas = a.schemas(s).await.unwrap();
    assert_eq!((schemas[0].name.as_str(), schemas[0].system), ("public", false));
    for (kind, names) in [
        (ObjectKind::Table, vec!["Users", "loose", "orders"]),
        (ObjectKind::View, vec!["active_users"]),
        (ObjectKind::MaterializedView, vec!["mv"]),
        (ObjectKind::Function, vec!["add", "add", "trg"]),
        (ObjectKind::Procedure, vec!["p"]),
        (ObjectKind::Trigger, vec!["t"]),
        (ObjectKind::Type, vec!["mood", "positive"]),
        (ObjectKind::Sequence, vec!["Users_id_seq", "s"]),
    ] {
        let list = a.objects(s, "public", kind).await.unwrap();
        assert_eq!(list.iter().map(|o| o.name.as_str()).collect::<Vec<_>>(), names, "{kind:?}");
        for o in &list {
            let d = a.definition(s, o).await.unwrap_or_else(|e| panic!("{o:?}: {e:?}"));
            assert!(d.to_uppercase().starts_with("CREATE"), "{d}");
        }
    }
    let users = table(&*a, s, "public", "Users").await.unwrap();
    let col = |n: &str| users.columns.iter().find(|c| c.name == n).unwrap();
    assert_eq!(col("mood").enum_values.as_ref().unwrap(), &["sad", "it's ok", "happy"]);
    assert_eq!(
        (col("n").category, col("tags").category, col("price").type_name.as_str()),
        (Some(Category::Number), Some(Category::Array), "numeric(30,10)")
    );
    assert_eq!(
        (col("id").identity.as_deref(), col("shout").generated.is_some(), col("shout").default.is_none()),
        (Some("always"), true, true)
    );
    assert_eq!(users.checks[0].name.as_deref(), Some("price_ok"));
    assert_eq!(users.uniques[0].columns, ["email"]);
    let orders = table(&*a, s, "public", "orders").await.unwrap();
    assert_eq!(orders.row_key, RowKey { kind: Some("primaryKey"), columns: vec!["id".into(), "line".into()] });
    let fk = &orders.foreign_keys[0];
    assert_eq!((fk.ref_table.as_str(), fk.ref_columns[0].as_str(), fk.on_delete.as_deref()), ("Users", "id", Some("CASCADE")));
    assert_eq!((orders.comment.as_deref(), orders.triggers.len()), (Some("What they've bought"), 1));
    assert!(orders.indexes.iter().any(|i| i.name == "orders_note" && i.columns == ["lower(note)"] && !i.constraint));
    assert!(table(&*a, s, "public", "loose").await.unwrap().not_editable.is_some());
    assert_eq!(table(&*a, s, "public", "nope").await.unwrap_err().kind, Kind::NotFound);
    let found = a.search(s, "ORDER", 50).await.unwrap();
    assert!(found.iter().any(|o| o.name == "orders" && o.kind == ObjectKind::Table), "{found:?}");
    for m in a.metrics(s).await.unwrap() {
        assert!(m.value.is_some() || m.unavailable.is_some(), "{m:?}");
    }
    for r in ["sessions", "longRunning", "locks", "tableSizes", "indexSizes", "databases", "replication"] {
        let g = a.report(s, r).await.unwrap_or_else(|e| panic!("{r}: {e:?}"));
        assert!(!g.columns.is_empty());
    }
    assert_eq!(a.report(s, "slowQueries").await.unwrap_err().kind, Kind::Unsupported);
    script(E, s, "CREATE EXTENSION pg_stat_statements; SELECT 1").await;
    assert!(!a.report(s, "slowQueries").await.unwrap().rows.is_empty());
}

#[tokio::test]
async fn definitions_recreate_the_same_table() {
    let Some((_, mut s)) = pg_database("definitions").await else { return };
    let a = adapter(E);
    script(E, &mut *s, SCHEMA).await;
    let mut before = Vec::new();
    let mut sql = String::new();
    for name in ["Users", "orders"] {
        let t = table(&*a, &mut *s, "public", name).await.unwrap();
        sql.push_str(&ddl::create_script(E, &t));
        sql.push('\n');
        before.push(t);
    }
    script(E, &mut *s, "DROP TABLE orders; DROP TABLE \"Users\" CASCADE").await;
    script(E, &mut *s, &sql).await;
    for t in before {
        let again = table(&*a, &mut *s, "public", &t.name).await.unwrap();
        assert_eq!(
            (again.columns, again.primary_key, again.foreign_keys, again.checks, again.uniques, again.comment),
            (t.columns, t.primary_key, t.foreign_keys, t.checks, t.uniques, t.comment)
        );
        assert_eq!(again.indexes.len(), t.indexes.len());
        assert_eq!(again.triggers.len(), t.triggers.len());
    }
}

#[tokio::test]
async fn values_keep_their_precision() {
    let Some((_, mut s)) = pg_database("precision").await else { return };
    let r = s
        .run(
            "SELECT 12345678901234567890.0123456789::numeric, 9223372036854775807::int8, 0.1::float8, 'NaN'::float8, true, '\\xdead'::bytea, null::int,
             '{\"b\":1, \"a\":2}'::json, array[1,null,3], '2024-02-29 12:00:00.123456+00'::timestamptz, interval '1 mon 2 days', '10.0.0.0/8'::cidr, 'ab'::char(4), 'é😀'::text",
            10,
        )
        .await
        .unwrap();
    let t = texts(&r.rows[0]);
    assert_eq!(t[..5], [Some("12345678901234567890.0123456789"), Some("9223372036854775807"), Some("0.1"), Some("NaN"), Some("true")]);
    assert_eq!(r.rows[0][5], Cell::Bytes(vec![0xde, 0xad]));
    assert_eq!(t[6..9], [None, Some("{\"b\":1, \"a\":2}"), Some("{1,NULL,3}")]);
    assert!(t[9].unwrap().starts_with("2024-02-2") && t[9].unwrap().contains(".123456"));
    assert_eq!((t[12], t[13]), (Some("ab  "), Some("é😀")));
    assert_eq!(
        (r.columns[0].category, r.columns[5].type_name.as_str(), r.columns[8].type_name.as_str()),
        (Category::Number, "bytea", "integer[]")
    );
}

#[tokio::test]
async fn limits_errors_and_notices() {
    let Some((_, mut s)) = pg_database("limits").await else { return };
    // Compiling the plan can take longer than running it, and is not what is measured here.
    s.run("SET jit = off", 1).await.unwrap();
    let start = Instant::now();
    let r = s.run("SELECT a.oid, repeat('x', 500) FROM pg_proc a, pg_proc b, pg_proc c -- all", 100).await.unwrap();
    assert!(r.truncated && r.rows.len() == 100);
    assert!(start.elapsed() < Duration::from_secs(3), "the server must stop early");
    assert_eq!(s.tx_state().await.unwrap(), TxState::None);
    let r = s.run("SELECT 1 WHERE false", 100).await.unwrap();
    assert!(!r.truncated && r.rows.is_empty() && r.columns.len() == 1);

    let e = s.run("SELECT 'é', nope FROM pg_class", 10).await.unwrap_err();
    assert_eq!((e.code.as_deref(), e.position), (Some("42703"), Some(12)));
    // Fails while the rows are read, inside the cursor
    let e = s.run("SELECT 1 / (g - 3) FROM generate_series(1, 5) g", 10).await.unwrap_err();
    assert_eq!(e.code.as_deref(), Some("22012"));
    assert_eq!(s.tx_state().await.unwrap(), TxState::None, "a failed query must not leave a transaction open");

    let r = s.run("DO $$ BEGIN RAISE NOTICE 'hello'; RAISE WARNING 'careful'; END $$", 10).await.unwrap();
    assert_eq!(
        r.notices.iter().map(|n| (n.severity.as_str(), n.message.as_str())).collect::<Vec<_>>(),
        [("NOTICE", "hello"), ("WARNING", "careful")]
    );
    assert_eq!(s.run("CREATE TABLE t AS SELECT generate_series(1, 5) a", 10).await.unwrap().affected, Some(5));
    let r = s.run("INSERT INTO t VALUES (6), (7), (8) RETURNING a", 2).await.unwrap();
    assert!(r.truncated && r.rows.len() == 2);
    assert_eq!(
        s.fetch("SELECT count(*) FROM t", &[]).await.unwrap()[0][0].text(),
        Some("8"),
        "a truncated INSERT still inserts everything"
    );
    assert_eq!(s.run("COPY t FROM STDIN", 1).await.unwrap_err().kind, Kind::Unsupported);
    s.run("VACUUM t", 1).await.expect("statements that refuse transactions");
}

#[tokio::test]
async fn transactions_follow_the_server() {
    let Some((_, mut s)) = pg_database("transactions").await else { return };
    script(E, &mut *s, "CREATE TABLE t (a int); BEGIN; INSERT INTO t VALUES (1)").await;
    assert_eq!(s.tx_state().await.unwrap(), TxState::Active);
    assert_eq!(s.run("SELECT * FROM t", 10).await.unwrap().rows.len(), 1);
    script(E, &mut *s, "SAVEPOINT a").await;
    assert!(s.run("SELECT nope", 10).await.is_err());
    assert_eq!(s.tx_state().await.unwrap(), TxState::Failed);
    assert_eq!(s.run("SELECT 1", 10).await.unwrap_err().code.as_deref(), Some("25P02"));
    script(E, &mut *s, "ROLLBACK TO a").await;
    assert_eq!(s.tx_state().await.unwrap(), TxState::Active);
    script(E, &mut *s, "COMMIT AND CHAIN").await;
    assert_eq!(s.tx_state().await.unwrap(), TxState::Active);
    script(E, &mut *s, "ROLLBACK").await;
    assert_eq!(s.tx_state().await.unwrap(), TxState::None);
    assert_eq!(s.fetch("SELECT count(*) FROM t", &[]).await.unwrap()[0][0].text(), Some("1"));
}

#[tokio::test]
async fn cancelling_and_losing_a_connection() {
    let Some((t, mut s)) = pg_database("cancelling").await else { return };
    let c = s.canceller();
    let start = Instant::now();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        c.cancel().await.unwrap();
    });
    assert_eq!(s.run("SELECT pg_sleep(30)", 10).await.unwrap_err().kind, Kind::Cancelled);
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(s.run("SELECT 1", 10).await.unwrap().rows.len(), 1, "the session stays usable");

    let pid = s.fetch("SELECT pg_backend_pid()", &[]).await.unwrap()[0][0].text().unwrap().to_string();
    let mut other = adapter(E).connect(&t).await.unwrap();
    pg::admin::stop_session(&mut *other, &pid, true).await.unwrap();
    let e = s.run("SELECT 1", 10).await.unwrap_err();
    assert_eq!(e.kind, Kind::ConnectionLost, "{e:?}");
    tokio::time::timeout(Duration::from_secs(2), async {
        while !s.is_closed() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the session knows that it is closed");
}

#[tokio::test]
async fn read_only_profiles_are_enforced_by_the_server() {
    let Some((mut t, mut s)) = pg_database("read_only").await else { return };
    script(E, &mut *s, "CREATE TABLE t (a int)").await;
    t.profile.read_only = true;
    let a = adapter(E);
    let mut ro = a.connect(&t).await.unwrap();
    assert!(a.info(&mut *ro).await.unwrap().read_only);
    assert_eq!(ro.run("INSERT INTO t VALUES (1)", 1).await.unwrap_err().kind, Kind::ReadOnly);
    // A function that writes is refused as well, which text inspection could never see.
    script(E, &mut *s, "CREATE FUNCTION w() RETURNS void LANGUAGE sql AS 'INSERT INTO t VALUES (1)'").await;
    assert_eq!(ro.run("SELECT w()", 1).await.unwrap_err().kind, Kind::ReadOnly);
}

#[tokio::test]
async fn browsing() {
    let Some((_, mut s)) = pg_database("browsing").await else { return };
    script(E, &mut *s, SCHEMA).await;
    script(E, &mut *s, "INSERT INTO loose SELECT g % 3, '{}' FROM generate_series(1, 25) g").await;
    let a = adapter(E);
    let t = table(&*a, &mut *s, "public", "Users").await.unwrap();
    let base = Browse { limit: 50, ..Default::default() };
    let p = data::browse(E, &mut *s, &t, &base).await.unwrap();
    assert_eq!((p.rows.len(), p.has_more, p.keys[1][0].text()), (2, false, Some("2")));
    assert_eq!(p.rows[0][5], Cell::Bytes(vec![0xde, 0xad, 0xbe, 0xef]));
    let f = |c: &str, op: &str, v: &str| Filter { column: c.into(), op: op.into(), value: v.into() };
    let mut count = async |b: Browse| data::count(E, &mut *s, &t, &b).await.unwrap();
    for (filter, n) in [
        (f("id", ">", "1"), 1),
        (f("email", "contains", "A@"), 1),
        (f("mood", "=", "happy"), 2),
        (f("born", ">=", "2024-01-01"), 1),
        (f("tags", "isNull", ""), 1),
        (f("id", "in", "1, 2,3"), 2),
        (f("active", "=", "true"), 2),
        (f("meta", "contains", "[1, 2]"), 1),
    ] {
        assert_eq!(count(Browse { filters: vec![filter.clone()], ..base.clone() }).await, n, "{filter:?}");
    }
    assert_eq!(count(Browse { filters: vec![f("id", "=", "1"), f("id", "=", "2")], any: true, ..base.clone() }).await, 2);
    assert_eq!(count(Browse { filters: vec![f("id", "=", "1")], condition: "price = 0 -- x".into(), ..base.clone() }).await, 0);
    let orders = table(&*a, &mut *s, "public", "orders").await.unwrap();
    let percent = Browse { filters: vec![f("note", "contains", "0%")], ..base.clone() };
    assert_eq!(data::count(E, &mut *s, &orders, &percent).await.unwrap(), 1);

    let loose = table(&*a, &mut *s, "public", "loose").await.unwrap();
    let b = Browse { limit: 10, offset: 20, sort: vec![Sort { column: "a".into(), desc: true }], ..Default::default() };
    let p = data::browse(E, &mut *s, &loose, &b).await.unwrap();
    assert_eq!((p.rows.len(), p.has_more), (5, false));
    let b = Browse { limit: 10, sort: vec![Sort { column: "b".into(), desc: true }], ..Default::default() };
    assert_eq!(data::browse(E, &mut *s, &loose, &b).await.unwrap().rows.len(), 10, "json has no order of its own");
    // Numbers sort as numbers, although they are read as text.
    s.exec("CREATE TABLE many (id int PRIMARY KEY, n int)", &[]).await.unwrap();
    s.exec("INSERT INTO many SELECT i, 100 - i FROM generate_series(8, 11) i", &[]).await.unwrap();
    let many = table(&*a, &mut *s, "public", "many").await.unwrap();
    let ids = |p: data::Page| p.rows.iter().map(|r| r[0].text().unwrap().to_string()).collect::<Vec<_>>();
    let b = Browse { limit: 10, ..Default::default() };
    assert_eq!(ids(data::browse(E, &mut *s, &many, &b).await.unwrap()), ["8", "9", "10", "11"]);
    let b = Browse { sort: vec![Sort { column: "n".into(), desc: false }], ..b };
    assert_eq!(ids(data::browse(E, &mut *s, &many, &b).await.unwrap()), ["11", "10", "9", "8"]);
    let e = data::browse(E, &mut *s, &t, &Browse { filters: vec![f("id", "=", "x")], ..base }).await.unwrap_err();
    assert_eq!(e.code.as_deref(), Some("22P02"));
}

#[tokio::test]
async fn editing() {
    let Some((_, mut s)) = pg_database("editing").await else { return };
    script(E, &mut *s, SCHEMA).await;
    let a = adapter(E);
    let t = table(&*a, &mut *s, "public", "Users").await.unwrap();
    let insert = RowChange::Insert {
        values: [
            edit(&[
                ("email", "c@x.io'--"),
                ("tags", "{x,y}"),
                ("meta", "{\"a\": 1}"),
                ("price", "99999999999999999999.0000000001"),
                ("active", "false"),
                ("mood", "it's ok"),
            ]),
            [("raw".to_string(), Edit::Hex("00ff".into())), ("seen".into(), Edit::Null), ("born".into(), Edit::Default)].into(),
        ]
        .into_iter()
        .flatten()
        .collect(),
    };
    let update = RowChange::Update {
        key: edit(&[("id", "1")]),
        values: [("price".to_string(), Edit::Text("5".into())), ("tags".into(), Edit::Null)].into(),
        original: edit(&[("price", "12345678901234567890.0123456789"), ("meta", "{\"k\": [1, 2]}"), ("f8", "0.1")]),
    };
    let done = data::apply(
        E,
        &mut *s,
        &t,
        &[insert, update.clone(), RowChange::Delete { key: edit(&[("id", "2")]), original: edit(&[("email", "b@x.io")]) }],
    )
    .await
    .unwrap();
    assert_eq!((done.inserted, done.updated, done.deleted), (1, 1, 1));
    let r = s
        .fetch("SELECT email::text, tags::text, price::text, raw, active, seen::text, mood::text FROM \"Users\" ORDER BY id", &[])
        .await
        .unwrap();
    assert_eq!(texts(&r[0])[..3], [Some("a@x.io"), None, Some("5.0000000000")]);
    assert_eq!(texts(&r[1])[..3], [Some("c@x.io'--"), Some("{x,y}"), Some("99999999999999999999.0000000001")]);
    assert_eq!(
        (&r[1][3], texts(&r[1])[4], texts(&r[1])[5], texts(&r[1])[6]),
        (&Cell::Bytes(vec![0, 255]), Some("false"), None, Some("it's ok"))
    );

    // The first change is valid, but the second is outdated, so neither is saved.
    let first = RowChange::Update { key: edit(&[("id", "1")]), values: edit(&[("code", "zz")]), original: Default::default() };
    let e = data::apply(E, &mut *s, &t, &[first, update]).await.unwrap_err();
    assert_eq!((e.kind, e.data.unwrap()["change"].as_i64()), (Kind::Conflict, Some(1)));
    assert_eq!(s.fetch("SELECT code::text FROM \"Users\" WHERE id = 1", &[]).await.unwrap()[0][0].text(), Some("ab"));
    let bad = RowChange::Update { key: edit(&[("id", "1")]), values: edit(&[("price", "-1")]), original: Default::default() };
    let e = data::apply(E, &mut *s, &t, &[bad]).await.unwrap_err();
    assert_eq!((e.code.as_deref(), e.data.unwrap()["change"].as_i64()), (Some("23514"), Some(0)));
    assert_eq!(s.tx_state().await.unwrap(), TxState::None);
    let v = data::value(E, &mut *s, &t, &edit(&[("id", "1")]), "meta").await.unwrap();
    assert_eq!(v.text(), Some("{\"k\": [1, 2]}"));
    let generated = RowChange::Update { key: edit(&[("id", "1")]), values: edit(&[("shout", "x")]), original: Default::default() };
    assert_eq!(data::apply(E, &mut *s, &t, &[generated]).await.unwrap_err().kind, Kind::Invalid);
}

#[tokio::test]
async fn plans() {
    let Some((_, mut s)) = pg_database("plans").await else { return };
    script(E, &mut *s, "CREATE TABLE t (a int PRIMARY KEY); INSERT INTO t SELECT generate_series(1, 1000)").await;
    let a = adapter(E);
    let p = a.explain(&mut *s, "SELECT * FROM t x JOIN t y USING (a) WHERE x.a < 100", false).await.unwrap();
    let root = p.root.unwrap();
    assert!(!p.measured && root.actual_rows.is_none() && root.total_cost.is_some() && !root.children.is_empty());
    // Measuring a DELETE really deletes, and the rollback brings the rows back.
    let p = a.explain(&mut *s, "DELETE FROM t", true).await.unwrap();
    assert!(p.measured && p.execution_ms.is_some() && p.root.unwrap().children[0].actual_rows == Some(1000.0));
    assert_eq!(s.fetch("SELECT count(*) FROM t", &[]).await.unwrap()[0][0].text(), Some("1000"));
    script(E, &mut *s, "BEGIN; DELETE FROM t WHERE a = 1").await;
    a.explain(&mut *s, "DELETE FROM t", true).await.unwrap();
    assert_eq!(s.fetch("SELECT count(*) FROM t", &[]).await.unwrap()[0][0].text(), Some("999"), "the open transaction is kept");
    script(E, &mut *s, "ROLLBACK").await;
    assert_eq!(a.explain(&mut *s, "SELECT nope FROM t", false).await.unwrap_err().position, Some(7));
}

#[tokio::test]
async fn roles() {
    use pg::roles::*;
    let Some((t, mut s)) = pg_database("roles").await else { return };
    script(E, &mut *s, "CREATE TABLE t (a int)").await;
    let mut run = async |c: RoleChange| {
        for sql in plan(&c).unwrap().statements {
            s.run(&sql, 1).await.unwrap();
        }
    };
    let name = || "test \"role".to_string();
    run(RoleChange::Create { name: name(), attributes: Attributes { login: Some(true), ..Default::default() } }).await;
    run(RoleChange::Join { role: "pg_monitor".into(), member: name() }).await;
    run(RoleChange::Grant {
        role: name(),
        schema: "public".into(),
        object: "t".into(),
        privileges: vec!["SELECT".into()],
        grantable: false,
    })
    .await;
    set_password(&mut *s, &name(), "x'y").await.unwrap();
    let r = list(&mut *s).await.unwrap().into_iter().find(|r| r.name == name()).unwrap();
    assert!(r.login && !r.superuser && r.member_of == ["pg_monitor"]);
    let p = privileges(&mut *s, &name()).await.unwrap();
    assert_eq!((p.len(), p[0].privilege.as_str(), p[0].object.as_str()), (1, "SELECT", "t"));
    let mut u = t.clone();
    (u.profile.username, u.password) = (name(), Some("x'y".to_string().into()));
    let mut user = adapter(E).connect(&u).await.unwrap();
    assert_eq!(user.run("INSERT INTO t VALUES (1)", 1).await.unwrap_err().kind, Kind::Permission);
    // Nothing breaks for a user without rights, and hidden values are not shown as zero.
    let info = adapter(E).info(&mut *user).await.unwrap();
    assert_eq!(info.superuser, Some(false));
    assert!(adapter(E).tables(&mut *user, "public", None).await.unwrap().len() == 1);
}
