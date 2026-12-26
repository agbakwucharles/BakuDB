//! Runs against MySQL, or against MariaDB if BAKUDB_TEST_MARIADB names the folder of its programs.
mod common;

use bakudb_core::{
    adapter::*,
    config::TlsMode,
    data::{self, Browse, Edit, Filter, RowChange},
    ddl::{self, Change},
    error::Kind,
    model::*,
};
use common::*;
use std::time::{Duration, Instant};

const SCHEMA: &str = r#"
CREATE TABLE `us``ers` (
  id bigint unsigned NOT NULL AUTO_INCREMENT PRIMARY KEY, email varchar(100) NOT NULL UNIQUE, mood enum('sad','it''s ok') DEFAULT 'sad', meta json,
  raw varbinary(20), pic blob, price decimal(30,10) DEFAULT '1.5', seen datetime(3) DEFAULT CURRENT_TIMESTAMP(3), active tinyint(1) DEFAULT 1, f double, t time, bits bit(4),
  shout varchar(100) GENERATED ALWAYS AS (upper(email)) STORED, note text COMMENT 'Free ''text''', CONSTRAINT price_ok CHECK (price >= 0)) COMMENT 'People';
CREATE TABLE orders (id int, line int, user_id bigint unsigned, PRIMARY KEY (id, line), KEY by_user (user_id, line), CONSTRAINT fk_user FOREIGN KEY (user_id) REFERENCES `us``ers` (id) ON DELETE CASCADE);
CREATE VIEW v AS SELECT email FROM `us``ers`;
CREATE PROCEDURE p(n int) BEGIN SELECT n; IF n > 1 THEN SELECT 2; END IF; END;
CREATE FUNCTION f(n int) RETURNS int DETERMINISTIC RETURN n + 1;
CREATE TRIGGER tr BEFORE INSERT ON orders FOR EACH ROW SET NEW.line = NEW.line + 0;
INSERT INTO `us``ers` (email, meta, raw, pic, price, seen, f, t, bits) VALUES ('a@x', '{"b": 1, "a": [1]}', x'00ff', x'de', 12345678901234567890.0123456789, '2024-02-29 10:00:00.5', 0.1, '-25:00:01', b'101'), ('b@x', NULL, NULL, NULL, 0, NULL, NULL, NULL, NULL);
INSERT INTO orders VALUES (1, 1, 1);
"#;

fn edit(v: &[(&str, &str)]) -> std::collections::BTreeMap<String, Edit> {
    v.iter().map(|(k, v)| (k.to_string(), Edit::Text(v.to_string()))).collect()
}

#[tokio::test]
async fn logins_and_tls() {
    let Some(s) = mysql() else { return };
    let a = adapter(my());
    let mut c = a.connect(&target(profile(my(), s, ""))).await.unwrap();
    assert_eq!(a.info(&mut *c).await.unwrap().encrypted, Some(true));
    let fails = async |f: &dyn Fn(&mut Target)| {
        let mut t = target(profile(my(), s, ""));
        f(&mut t);
        a.connect(&t).await.err().expect("must fail")
    };
    assert_eq!(fails(&|t| t.password = Some("wrong".to_string().into())).await.kind, Kind::Auth);
    assert_eq!(fails(&|t| t.password = None).await.kind, Kind::NeedsSecret);
    assert_eq!(fails(&|t| t.profile.tls.ca_file = None).await.kind, Kind::Tls);
    assert_eq!(fails(&|t| t.profile.host = "127.0.0.1".into()).await.kind, Kind::Tls);
    let dead = free_port();
    assert_eq!(fails(&|t| t.profile.port = dead).await.kind, Kind::Network);
    for (mode, encrypted) in [(TlsMode::Prefer, true), (TlsMode::Require, true), (TlsMode::VerifyCa, true), (TlsMode::Disable, false)] {
        let mut t = target(profile(my(), s, ""));
        t.profile.tls.mode = mode;
        let mut c = a.connect(&t).await.unwrap_or_else(|e| panic!("{mode:?} {e:?}"));
        assert_eq!(a.info(&mut *c).await.unwrap().encrypted, Some(encrypted), "{mode:?}");
    }
}

#[tokio::test]
async fn introspection() {
    let Some((_, mut s)) = mysql_database("introspection").await else { return };
    let a = adapter(my());
    script(my(), &mut *s, SCHEMA).await;
    let t = table(&*a, &mut *s, "introspection", "us`ers").await.unwrap();
    let col = |n: &str| t.columns.iter().find(|c| c.name == n).unwrap();
    assert_eq!(col("mood").enum_values.as_ref().unwrap(), &["sad", "it's ok"]);
    assert_eq!(
        (col("id").identity.is_some(), col("active").category, col("shout").generated.is_some()),
        (true, Some(Category::Bool), true)
    );
    assert_eq!(
        (col("mood").default.as_deref(), col("seen").default.as_deref().map(str::to_uppercase), col("note").comment.as_deref()),
        (Some("'sad'"), Some("CURRENT_TIMESTAMP(3)".into()), Some("Free 'text'"))
    );
    // In MariaDB, JSON is text with a check.
    let checks = if my() == Engine::Mariadb { 2 } else { 1 };
    assert_eq!((t.comment.as_deref(), t.checks.len(), t.uniques.len(), t.row_key.kind), (Some("People"), checks, 1, Some("primaryKey")));
    let o = table(&*a, &mut *s, "introspection", "orders").await.unwrap();
    assert_eq!(
        (o.foreign_keys[0].ref_table.as_str(), o.foreign_keys[0].on_delete.as_deref(), o.triggers.len()),
        ("us`ers", Some("CASCADE"), 1)
    );
    assert!(o.indexes.iter().any(|i| i.name == "by_user" && i.columns == ["user_id", "line"]));
    for kind in [ObjectKind::Table, ObjectKind::View, ObjectKind::Procedure, ObjectKind::Function, ObjectKind::Trigger, ObjectKind::Index] {
        let list = a.objects(&mut *s, "introspection", kind).await.unwrap();
        assert!(!list.is_empty(), "{kind:?}");
        for o in list {
            assert!(a.definition(&mut *s, &o).await.unwrap_or_else(|e| panic!("{o:?} {e:?}")).contains("CREATE"));
        }
    }
    assert!(a.search(&mut *s, "ORDER", 10).await.unwrap().iter().any(|o| o.name == "orders"));
    for r in ["sessions", "longRunning", "tableSizes", "locks", "users", "grants", "slowQueries", "replication"] {
        if r == "locks" && my() == Engine::Mariadb {
            continue;
        }
        let g = a.report(&mut *s, r).await.unwrap_or_else(|e| panic!("{r}: {e:?}"));
        assert!(r != "users" || g.rows.iter().any(|x| x[0].text() == Some("root") && x[3].text() == Some("N")), "{:?}", g.rows);
    }
    assert!(a.metrics(&mut *s).await.unwrap().iter().any(|m| m.key == "databaseSize" && m.value.is_some()));
    // The generated statement, not only the stored one, has to create the same table.
    let spec = ddl::TableSpec { name: "copy".into(), checks: vec![], ..(&t).into() };
    script(my(), &mut *s, &ddl::create_table(my(), &spec, true).unwrap()).await;
    let copy = table(&*a, &mut *s, "introspection", "copy").await.unwrap();
    assert_eq!((copy.columns, copy.comment), (t.columns, t.comment));
}

#[tokio::test]
async fn running_statements() {
    let Some((t, mut s)) = mysql_database("running").await else { return };
    script(my(), &mut *s, SCHEMA).await;
    let r = s.run("SELECT id, price, raw, meta, seen, f, t, active, bits FROM `us``ers` ORDER BY id", 10).await.unwrap();
    assert_eq!(r.rows[0][1].text(), Some("12345678901234567890.0123456789"));
    assert_eq!(
        (&r.rows[0][2], r.rows[0][4].text(), r.rows[0][6].text(), &r.rows[0][8]),
        (&Cell::Bytes(vec![0, 255]), Some("2024-02-29 10:00:00.500"), Some("-25:00:01"), &Cell::Bytes(vec![5]))
    );
    assert_eq!((r.columns[0].type_name.as_str(), r.columns[7].category), ("bigint unsigned", Category::Bool));
    script(my(), &mut *s, "CREATE TABLE n (i int); INSERT INTO n WITH RECURSIVE x(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM x WHERE i < 1000) SELECT i FROM x").await;
    let start = Instant::now();
    let r = s.run("SELECT a.i, b.i FROM n a, n b, n c", 50).await.unwrap();
    assert!(r.truncated && r.rows.len() == 50 && start.elapsed() < Duration::from_secs(5));
    assert_eq!(s.run("SELECT i FROM n", 5000).await.unwrap().rows.len(), 1000, "the limit does not stay in effect");
    let r = s.run("CALL p(5)", 10).await.unwrap();
    assert!(r.rows[0][0].text() == Some("5") && r.notices[0].message.contains("1 more"), "{r:?}");
    let r = s.run("DROP TABLE IF EXISTS nope", 1).await.unwrap();
    assert!(r.notices[0].message.contains("nope"));
    assert_eq!(s.run("SELEC 1", 1).await.unwrap_err().kind, Kind::Database);

    let c = s.canceller();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        c.cancel().await.unwrap();
    });
    let start = Instant::now();
    // An interrupted SLEEP returns 1 instead of an error, so a real query is used.
    let e = s.run("SELECT count(*) FROM n a, n b, n c, n d WHERE a.i * b.i + c.i * d.i = 7", 1).await.unwrap_err();
    assert!(e.kind == Kind::Cancelled && start.elapsed() < Duration::from_secs(10), "{e:?}");

    script(my(), &mut *s, "START TRANSACTION; DELETE FROM orders").await;
    assert_eq!(s.tx_state().await.unwrap(), TxState::Active);
    script(my(), &mut *s, "CREATE TABLE implicit (a int)").await;
    assert_eq!(s.tx_state().await.unwrap(), TxState::None, "DDL commits, and that has to be visible");
    let mut ro = t.clone();
    ro.profile.read_only = true;
    let mut r = adapter(my()).connect(&ro).await.unwrap();
    assert!(adapter(my()).info(&mut *r).await.unwrap().read_only);
    assert_eq!(r.run("DELETE FROM orders", 1).await.unwrap_err().kind, Kind::ReadOnly);
}

#[tokio::test]
async fn editing_rows() {
    let Some((_, mut s)) = mysql_database("editing").await else { return };
    let a = adapter(my());
    script(my(), &mut *s, SCHEMA).await;
    let t = table(&*a, &mut *s, "editing", "us`ers").await.unwrap();
    let f = Browse {
        limit: 10,
        filters: vec![Filter { column: "email".into(), op: "contains".into(), value: "A@".into() }],
        ..Default::default()
    };
    let p = data::browse(my(), &mut *s, &t, &f).await.unwrap();
    let on_screen = |c: &str| p.rows[0][p.columns.iter().position(|x| x.name == c).unwrap()].text().unwrap().to_string();
    assert_eq!(p.rows.len(), 1);
    // Every value goes back exactly as it was shown, so nothing may look changed.
    let original: std::collections::BTreeMap<_, _> =
        ["email", "meta", "price", "seen", "f", "t", "active", "mood"].iter().map(|c| (c.to_string(), Edit::Text(on_screen(c)))).collect();
    let changes = [
        RowChange::Update {
            key: edit(&[("id", "1")]),
            values: [
                ("note".to_string(), Edit::Text("a\\'b😀".into())),
                ("raw".into(), Edit::Hex("01".into())),
                ("mood".into(), Edit::Default),
            ]
            .into(),
            original,
        },
        RowChange::Update { key: edit(&[("id", "2")]), values: edit(&[("price", "0")]), original: Default::default() },
        RowChange::Insert { values: Default::default() },
    ];
    // An empty email violates NOT NULL, so everything is undone.
    let e = data::apply(my(), &mut *s, &t, &changes).await.unwrap_err();
    assert_eq!(e.data.unwrap()["change"].as_i64(), Some(2));
    assert_eq!(s.fetch("SELECT count(*) FROM `us``ers` WHERE note IS NOT NULL", &[]).await.unwrap()[0][0].text(), Some("0"));
    data::apply(my(), &mut *s, &t, &changes[..2]).await.expect("writing the same value again still finds the row");
    let r = s.fetch("SELECT note, raw FROM `us``ers` WHERE id = 1", &[]).await.unwrap();
    assert_eq!((r[0][0].text(), &r[0][1]), (Some("a\\'b😀"), &Cell::Bytes(vec![1])));
    // The preview has to mean the same as the bound statement.
    script(my(), &mut *s, &data::preview(my(), &t, &changes[..1]).unwrap()).await;
    let r = s.fetch("SELECT note FROM `us``ers` WHERE id = 1", &[]).await.unwrap();
    assert_eq!(r[0][0].text(), Some("a\\'b😀"));
}

#[tokio::test]
async fn schema_changes_and_plans() {
    let Some((_, mut s)) = mysql_database("changes").await else { return };
    let a = adapter(my());
    script(my(), &mut *s, SCHEMA).await;
    script(my(), &mut *s, "DELETE FROM orders").await;
    let (sch, tab) = (|| "changes".to_string(), || "orders".to_string());
    let old = table(&*a, &mut *s, "changes", "orders").await.unwrap().columns[2].clone();
    let col = |n: &str| ColumnDef { name: n.into(), type_name: "varchar(20)".into(), nullable: true, ..Default::default() };
    let changes = [
        Change::AddColumn { schema: sch(), table: tab(), column: ColumnDef { comment: Some("it's".into()), ..col("x") } },
        Change::AlterColumn {
            schema: sch(),
            table: tab(),
            from: col("x"),
            to: ColumnDef { default: Some("'q'".into()), nullable: false, ..col("y") },
            using: None,
        },
        Change::AddUnique { schema: sch(), table: tab(), key: KeyDef { name: Some("uq".into()), columns: vec!["y".into()] } },
        Change::DropConstraint { schema: sch(), table: tab(), name: "uq".into(), kind: "unique".into() },
        Change::DropConstraint { schema: sch(), table: tab(), name: "fk_user".into(), kind: "foreignKey".into() },
        Change::Comment { schema: sch(), table: tab(), column: Some(old), text: Some("owner".into()) },
        Change::Comment { schema: sch(), table: tab(), column: None, text: Some("Orders".into()) },
        Change::RenameTable { schema: sch(), table: tab(), to: "bought".into() },
    ];
    script(my(), &mut *s, &ddl::plan(my(), &changes).unwrap().script()).await;
    let t = table(&*a, &mut *s, "changes", "bought").await.unwrap();
    assert!(t.foreign_keys.is_empty() && t.uniques.is_empty() && t.comment.as_deref() == Some("Orders"));
    assert_eq!((t.columns[2].comment.as_deref(), t.columns[3].name.as_str(), t.columns[3].nullable), (Some("owner"), "y", false));
    let p = a.explain(&mut *s, "SELECT y, count(*) FROM bought WHERE id > 1 GROUP BY y ORDER BY 2", true).await.unwrap();
    assert!(p.measured && p.root.as_ref().unwrap().actual_ms.is_some(), "{p:?}");
    assert!(a.explain(&mut *s, "SELECT * FROM bought", false).await.unwrap().root.unwrap().actual_ms.is_none());
    assert_eq!(a.explain(&mut *s, "DELETE FROM bought", true).await.unwrap_err().kind, Kind::Unsupported);
}
