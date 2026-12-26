//! Backup and restore with the real tools.
mod common;
use bakudb_core::{adapter::Target, backup::*, config::Profile, error::Kind, job::Job, model::*};
use common::*;

async fn rows(e: Engine, t: &Target, sql: &str) -> Vec<Row> {
    adapter(e).connect(t).await.unwrap().fetch(sql, &[]).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn postgres_backups() {
    let e = Engine::Postgres;
    let Some((t, mut s)) = pg_database("bk_src").await else { return };
    script(e, &mut *s, "create schema \"Od'd=x\"; create table \"Od'd=x\".\"T\" (id int primary key, v text); insert into \"Od'd=x\".\"T\" select g, 'v' || g from generate_series(1, 500) g; create table other (i int)").await;
    let srv = postgres().unwrap();
    let tool_dir = Some(srv.bin.display().to_string());
    let server = adapter(e).info(&mut *s).await.unwrap().version;
    let q = "select id::text, v from \"Od'd=x\".\"T\" order by id";
    let want = s.fetch(q, &[]).await.unwrap();
    for (n, format) in ["custom", "sql"].into_iter().enumerate() {
        let file = srv.dir.join(format!("b{n}"));
        let o = BackupOptions { format: format.into(), tool_dir: tool_dir.clone(), schemas: vec!["Od'd=x".into()], ..Default::default() };
        let d = backup(&Job::quiet(), e, &t, &server, &o, &file).await.unwrap_or_else(|e| panic!("{e:?}"));
        assert!(d.bytes > 500);
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions()) & 0o777, 0o600);
        let i = inspect(&file, tool_dir.as_deref()).await.unwrap();
        assert_eq!((i.format.as_str(), i.engine), (format, Some(e)));
        assert!(i.entries.iter().any(|x| x.contains("TABLE") && x.contains('T')), "{:?}", i.entries);
        assert!(!i.entries.iter().any(|x| x.contains("other")), "only the chosen schema");
        let (to, s2) = pg_database(&format!("bk_dst{n}")).await.unwrap();
        drop(s2);
        let ro = RestoreOptions { single_transaction: true, tool_dir: tool_dir.clone(), ..Default::default() };
        let r = restore(&Job::quiet(), e, &to, &server, format, &file, &ro).await.unwrap();
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(rows(e, &to, q).await, want);
        // A second time the objects exist, and nothing changes.
        let r = restore(&Job::quiet(), e, &to, &server, format, &file, &ro).await.unwrap();
        assert!(!r.errors.is_empty() && !r.partial);
        if format == "custom" {
            let r = restore(&Job::quiet(), e, &to, &server, format, &file, &RestoreOptions { clean: true, ..ro.clone() }).await.unwrap();
            assert!(r.errors.is_empty(), "{:?}", r.errors);
        }
        let ro_target = Target { profile: Profile { read_only: true, ..to.profile.clone() }, ..to };
        assert_eq!(restore(&Job::quiet(), e, &ro_target, &server, format, &file, &ro).await.unwrap_err().kind, Kind::ReadOnly);
    }
    // Problems leave no file, and never show the password.
    let file = srv.dir.join("none");
    let wrong = Target { password: Some("nope-secret".to_string().into()), ..t.clone() };
    let o = BackupOptions { tool_dir, ..Default::default() };
    let x = backup(&Job::quiet(), e, &wrong, &server, &o, &file).await.unwrap_err();
    assert_eq!(x.kind, Kind::Auth, "{x:?}");
    assert!(!format!("{x:?}").contains("nope-secret"));
    let x = backup(&Job::quiet(), e, &t, "99.1", &o, &file).await.unwrap_err();
    assert_eq!(x.kind, Kind::Unsupported);
    // Without a CA file the test certificate is not trusted.
    let mut strict = t.clone();
    strict.profile.tls.ca_file = Some(srv.dir.join("ca-other.pem").display().to_string());
    let x = backup(&Job::quiet(), e, &strict, &server, &o, &file).await.unwrap_err();
    assert!(x.detail.unwrap().contains("certificate"));
    let job = Job::quiet();
    s.exec("begin", &[]).await.unwrap();
    s.exec("lock table other in access exclusive mode", &[]).await.unwrap();
    let stop = job.stop.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        stop.cancel();
    });
    assert_eq!(backup(&job, e, &t, &server, &o, &file).await.unwrap_err().kind, Kind::Cancelled);
    assert!(!file.exists());
    assert!(!std::fs::read_dir(&srv.dir).unwrap().flatten().any(|f| f.file_name().to_string_lossy().ends_with(".partial")));
}

#[tokio::test(flavor = "multi_thread")]
async fn mysql_backups() {
    let e = my();
    let Some((t, mut s)) = mysql_database("bk_src").await else { return };
    script(e, &mut *s, "create table t (id int primary key, v varchar(50), b blob); insert into t values (1, 'a;b''\\\\ü', X'00ff'), (2, null, null); create trigger tr before insert on t for each row set new.v = concat(new.v, '!'); create view v as select id from t;\nDELIMITER //\ncreate procedure p() begin select 1; select 2; end//\nDELIMITER ;").await;
    let srv = mysql().unwrap();
    let tool_dir = Some(srv.bin.display().to_string());
    let file = srv.dir.join("b.sql");
    let o = BackupOptions { tool_dir: tool_dir.clone(), ..Default::default() };
    backup(&Job::quiet(), e, &t, "", &o, &file).await.unwrap_or_else(|e| panic!("{e:?}"));
    let i = inspect(&file, None).await.unwrap();
    assert_eq!(i.engine, Some(e));
    let (to, mut s2) = mysql_database("bk_dst").await.unwrap();
    let r = restore(&Job::quiet(), e, &to, "", "sql", &file, &RestoreOptions { stop_on_error: true, ..Default::default() }).await.unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    let q = "select * from t order by id";
    assert_eq!(s2.fetch(q, &[]).await.unwrap(), s.fetch(q, &[]).await.unwrap());
    assert_eq!(s2.fetch("select count(*) from v", &[]).await.unwrap()[0][0].text(), Some("2"));
    assert_eq!(
        s2.fetch("select count(*) from information_schema.routines where routine_schema = 'bk_dst'", &[]).await.unwrap()[0][0].text(),
        Some("1")
    );
    assert_eq!(
        s2.fetch("select count(*) from information_schema.triggers where trigger_schema = 'bk_dst'", &[]).await.unwrap()[0][0].text(),
        Some("1")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn sqlite_backups() {
    let e = Engine::Sqlite;
    let (dir, t) = sqlite_file();
    let mut s = adapter(e).connect(&t).await.unwrap();
    script(e, &mut *s, "create table p (id integer primary key, v, d real, t text, b blob); insert into p values (1, 5, 1.5, '007', x'00'), (2, 'five', 2.0, '12', null), (3, null, null, '', null), (4, '5', 0.1, '1e3', x''); create index i on p (v); create view w as select id from p; create trigger tr after insert on p begin update p set v = 9 where id = new.id; end").await;
    let q = "select id, typeof(v), v, d, t, b from p order by id";
    let want = s.fetch(q, &[]).await.unwrap();
    for format in ["sqlite", "sql"] {
        let file = dir.path().join(format!("b.{format}"));
        backup(&Job::quiet(), e, &t, "", &BackupOptions { format: format.into(), ..Default::default() }, &file).await.unwrap();
        let i = inspect(&file, None).await.unwrap();
        assert_eq!((i.format.as_str(), i.engine), (format, Some(e)));
        let (_keep, to) = sqlite_file();
        let r =
            restore(&Job::quiet(), e, &to, "", format, &file, &RestoreOptions { stop_on_error: true, ..Default::default() }).await.unwrap();
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(rows(e, &to, q).await, want, "{format}");
        assert_eq!(rows(e, &to, "select count(*) from sqlite_master").await, rows(e, &t, "select count(*) from sqlite_master").await);
    }
    let same = expand(&t);
    assert_eq!(restore(&Job::quiet(), e, &t, "", "sqlite", &same, &RestoreOptions::default()).await.unwrap_err().kind, Kind::Invalid);
}
fn expand(t: &Target) -> std::path::PathBuf {
    t.profile.file.clone().into()
}
