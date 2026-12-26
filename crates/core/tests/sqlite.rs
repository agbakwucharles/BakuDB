mod common;

use bakudb_core::{
    adapter::*,
    data::{self, Browse, Edit, Filter, RowChange},
    ddl::{self, Change},
    error::Kind,
    model::*,
};
use common::*;
use std::time::{Duration, Instant};

const E: Engine = Engine::Sqlite;
const SCHEMA: &str = r#"
CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL UNIQUE, "odd ""name" TEXT DEFAULT 'x', score REAL, photo BLOB, up TEXT AS (upper(email)) STORED, CHECK (score >= 0));
CREATE TABLE "order" (a INT, b INT, user INT REFERENCES users ON DELETE CASCADE, PRIMARY KEY (a, b)) WITHOUT ROWID;
CREATE TABLE loose (v, rowid TEXT);
CREATE INDEX by_score ON users (score DESC) WHERE score > 1;
CREATE VIEW v AS SELECT email FROM users;
CREATE TRIGGER tr AFTER DELETE ON users BEGIN DELETE FROM loose; SELECT CASE WHEN 1 THEN 2 END; END;
CREATE VIRTUAL TABLE docs USING fts5(body);
INSERT INTO users (email, score, photo) VALUES ('a@x', 1.5, x'00ff'), ('b@x', NULL, NULL);
INSERT INTO "order" VALUES (1, 2, 1);
INSERT INTO loose VALUES (5, 'r'), ('5', 's'), (9223372036854775807, 't'), (0.1, 'u');
"#;

async fn open() -> (tempfile::TempDir, Target, Box<dyn Session>) {
    let (d, t) = sqlite_file();
    let mut s = adapter(E).connect(&t).await.unwrap();
    script(E, &mut *s, SCHEMA).await;
    (d, t, s)
}
fn edit(v: &[(&str, &str)]) -> std::collections::BTreeMap<String, Edit> {
    v.iter().map(|(k, v)| (k.to_string(), Edit::Text(v.to_string()))).collect()
}

#[tokio::test]
async fn introspection() {
    let (_d, _, mut s) = open().await;
    let a = adapter(E);
    let info = a.info(&mut *s).await.unwrap();
    assert!(info.version.starts_with('3') && !info.capabilities.roles && info.capabilities.edit_data);
    let users = table(&*a, &mut *s, "main", "users").await.unwrap();
    assert_eq!(users.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["id", "email", "odd \"name", "score", "photo", "up"]);
    assert!(users.columns[5].generated.is_some());
    assert_eq!(
        (users.checks[0].expression.as_str(), users.uniques[0].columns[0].as_str(), users.row_key.kind),
        ("score >= 0", "email", Some("rowid"))
    );
    assert!(users.indexes.iter().any(|i| i.name == "by_score" && !i.constraint) && users.triggers.len() == 1);
    let order = table(&*a, &mut *s, "main", "order").await.unwrap();
    assert_eq!(order.row_key, RowKey { kind: Some("primaryKey"), columns: vec!["a".into(), "b".into()] });
    assert_eq!((order.foreign_keys[0].ref_columns[0].as_str(), order.foreign_keys[0].on_delete.as_deref()), ("id", Some("CASCADE")));
    // A column that is called rowid hides the real one, so another alias is used.
    assert_eq!(table(&*a, &mut *s, "main", "loose").await.unwrap().row_key.columns, ["_rowid_"]);
    assert_eq!(table(&*a, &mut *s, "main", "docs").await.unwrap().kind, "virtualTable");
    for kind in [ObjectKind::Table, ObjectKind::View, ObjectKind::Index, ObjectKind::Trigger] {
        let list = a.objects(&mut *s, "main", kind).await.unwrap();
        assert!(!list.is_empty());
        for o in list {
            assert!(a.definition(&mut *s, &o).await.unwrap().starts_with("CREATE"));
        }
    }
    assert_eq!(a.search(&mut *s, "ORD", 10).await.unwrap()[0].name, "order");
    assert!(a.metrics(&mut *s).await.unwrap().iter().any(|m| m.key == "databaseSize" && m.value.unwrap() > 0.0));
    assert_eq!(a.report(&mut *s, "integrity").await.unwrap().rows[0][0].text(), Some("ok"));
    a.report(&mut *s, "settings").await.unwrap();
    a.report(&mut *s, "tableSizes").await.unwrap();
    let p = a.explain(&mut *s, "SELECT * FROM users WHERE email = 'a'", false).await.unwrap();
    assert!(p.raw.contains("SEARCH") && p.root.unwrap().children.len() == 1);
}

#[tokio::test]
async fn running_statements() {
    let (_d, _, mut s) = open().await;
    let r = s.run("SELECT v FROM loose ORDER BY rowid", 10).await.unwrap();
    assert_eq!(r.rows.iter().map(|r| r[0].text().unwrap()).collect::<Vec<_>>(), ["5", "5", "9223372036854775807", "0.1"]);
    let start = Instant::now();
    let r = s.run("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT i FROM n", 100).await.unwrap();
    assert!(r.truncated && r.rows.len() == 100 && start.elapsed() < Duration::from_secs(2));
    assert_eq!(s.run("UPDATE loose SET v = 1", 1).await.unwrap().affected, Some(4));
    assert_eq!(s.run("CREATE TABLE z (a)", 1).await.unwrap().affected, Some(0), "DDL does not repeat the last count");
    let r = s.run("INSERT INTO z VALUES (1), (2), (3) RETURNING a", 1).await.unwrap();
    assert!(r.truncated);
    assert_eq!(s.fetch("SELECT count(*) FROM z", &[]).await.unwrap()[0][0].text(), Some("3"));
    let e = s.run("SELECT 'é', nope FROM users", 1).await.unwrap_err();
    assert_eq!(e.position, Some(12), "{e:?}");

    let c = s.canceller();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        c.cancel().await.unwrap();
    });
    let e = s.run("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n", 1).await.unwrap_err();
    assert_eq!(e.kind, Kind::Cancelled);
    script(E, &mut *s, "BEGIN; SAVEPOINT a; DELETE FROM z; ROLLBACK TO a").await;
    assert_eq!(s.tx_state().await.unwrap(), TxState::Active);
    script(E, &mut *s, "ROLLBACK").await;
    assert_eq!(s.tx_state().await.unwrap(), TxState::None);
}

#[tokio::test]
async fn editing_rows() {
    let (_d, _, mut s) = open().await;
    let a = adapter(E);
    let users = table(&*a, &mut *s, "main", "users").await.unwrap();
    let p = data::browse(E, &mut *s, &users, &Browse { limit: 10, ..Default::default() }).await.unwrap();
    assert_eq!((p.keys[0][0].text(), &p.rows[0][4]), (Some("1"), &Cell::Bytes(vec![0, 255])));
    let changes = [
        RowChange::Insert { values: edit(&[("email", "c'@x"), ("score", "2")]) },
        RowChange::Update {
            key: edit(&[("rowid", "1")]),
            values: [("photo".to_string(), Edit::Hex("aa".into())), ("score".into(), Edit::Null)].into(),
            original: [
                ("score".to_string(), Edit::Text("1.5".into())),
                ("email".into(), Edit::Text("a@x".into())),
                ("photo".into(), Edit::Hex("00ff".into())),
            ]
            .into(),
        },
        RowChange::Delete { key: edit(&[("rowid", "2")]), original: [("score".to_string(), Edit::Null)].into() },
    ];
    let done = data::apply(E, &mut *s, &users, &changes).await.unwrap();
    assert_eq!((done.inserted, done.updated, done.deleted), (1, 1, 1));
    let r = s.fetch("SELECT id, email, \"odd \"\"name\", typeof(score), photo FROM users ORDER BY id", &[]).await.unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!(
        (r[0][3].text(), &r[0][4], r[1][2].text(), r[1][3].text()),
        (Some("null"), &Cell::Bytes(vec![0xaa]), Some("x"), Some("real"))
    );
    // Both rows hold 5, once as a number and once as text. Only the chosen one changes.
    script(E, &mut *s, "INSERT INTO loose VALUES (5, 'r'), ('5', 's')").await;
    let loose = table(&*a, &mut *s, "main", "loose").await.unwrap();
    let p = data::browse(
        E,
        &mut *s,
        &loose,
        &Browse { limit: 10, filters: vec![Filter { column: "rowid".into(), op: "=".into(), value: "r".into() }], ..Default::default() },
    )
    .await
    .unwrap();
    let key = edit(&[("_rowid_", p.keys[0][0].text().unwrap())]);
    data::apply(
        E,
        &mut *s,
        &loose,
        &[RowChange::Update { key: key.clone(), values: edit(&[("rowid", "changed")]), original: edit(&[("v", "5")]) }],
    )
    .await
    .unwrap();
    let stale = RowChange::Delete { key, original: edit(&[("v", "6")]) };
    assert_eq!(data::apply(E, &mut *s, &loose, &[stale]).await.unwrap_err().kind, Kind::Conflict);
    let default = RowChange::Update {
        key: edit(&[("rowid", "1")]),
        values: [("score".to_string(), Edit::Default)].into(),
        original: Default::default(),
    };
    assert_eq!(data::apply(E, &mut *s, &users, &[default]).await.unwrap_err().kind, Kind::Unsupported);
}

#[tokio::test]
async fn files_locks_and_read_only() {
    let (d, t, mut s) = open().await;
    let a = adapter(E);
    let mut ro = t.clone();
    ro.profile.read_only = true;
    let mut r = a.connect(&ro).await.unwrap();
    assert_eq!(r.run("DELETE FROM users", 1).await.unwrap_err().kind, Kind::ReadOnly);
    let mut missing = t.clone();
    missing.profile.file = d.path().join("nope.db").display().to_string();
    assert_eq!(a.connect(&missing).await.err().unwrap().kind, Kind::NotFound);
    assert!(!d.path().join("nope.db").exists(), "a typing mistake must not create a file");
    std::fs::write(d.path().join("text.db"), "this is not a database, only some text".repeat(50)).unwrap();
    missing.profile.file = d.path().join("text.db").display().to_string();
    assert!(a.connect(&missing).await.err().unwrap().hint.unwrap().contains("not an SQLite database"));
    script(E, &mut *s, "BEGIN IMMEDIATE").await;
    let mut other = a.connect(&t).await.unwrap();
    other.exec("PRAGMA busy_timeout = 100", &[]).await.unwrap();
    let e = other.run("DELETE FROM loose", 1).await.unwrap_err();
    assert!(e.kind == Kind::Locked && e.hint.is_some());
}

#[tokio::test]
async fn schema_changes() {
    let (_d, _, mut s) = open().await;
    let a = adapter(E);
    let col = |n: &str, t: &str| ColumnDef { name: n.into(), type_name: t.into(), nullable: true, ..Default::default() };
    let changes = [
        Change::AddColumn { schema: "main".into(), table: "loose".into(), column: col("extra", "TEXT") },
        Change::AlterColumn {
            schema: "main".into(),
            table: "loose".into(),
            from: col("extra", "TEXT"),
            to: col("more", "TEXT"),
            using: None,
        },
        Change::CreateIndex {
            schema: "main".into(),
            table: "loose".into(),
            name: "li".into(),
            unique: false,
            method: None,
            columns: vec!["more".into()],
            filter: None,
            concurrently: false,
        },
        Change::RenameTable { schema: "main".into(), table: "loose".into(), to: "tight".into() },
        Change::CreateView {
            schema: "main".into(),
            name: "v".into(),
            query: "SELECT id FROM users;".into(),
            materialized: false,
            replace: true,
        },
        Change::DropObject {
            kind: ObjectKind::Trigger,
            schema: "main".into(),
            name: "tr".into(),
            cascade: false,
            table: None,
            arguments: None,
        },
    ];
    let p = ddl::plan(E, &changes).unwrap();
    assert!(p.transactional && p.destructive);
    script(E, &mut *s, &p.script()).await;
    let t = table(&*a, &mut *s, "main", "tight").await.unwrap();
    assert!(t.columns.iter().any(|c| c.name == "more") && t.indexes[0].name == "li");
}
