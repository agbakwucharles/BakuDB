//! Editor tabs, transactions, files and tunnels, against real servers.
mod common;
use bakudb_core::{
    adapter::{Target, table},
    config::Profile,
    error::Kind,
    export::{self, ExportOptions, FileFormat},
    import::{self, ImportOptions, Mapping, Source},
    job::Job,
    manager::{Manager, Open, RunRequest, Secrets},
    model::*,
    script::{self, ScriptOptions},
};
use common::*;
use std::{path::Path, sync::Arc, time::Duration};

async fn open(m: &Manager, t: Target) -> Arc<Open> {
    m.connect(t.profile, Secrets { password: t.password, ssh: None }).await.unwrap()
}
#[tokio::test(flavor = "multi_thread")]
async fn tabs_have_their_own_transactions() {
    for e in [Engine::Postgres, Engine::Mysql, Engine::Sqlite] {
        let dir = tempfile::tempdir().unwrap();
        let mut keep = None;
        let t = match e {
            Engine::Postgres => pg_database("tabs").await.map(|x| x.0),
            Engine::Mysql => mysql_database("tabs").await.map(|x| x.0),
            _ => {
                let (d, t) = sqlite_file();
                keep = Some(d);
                Some(t)
            }
        };
        let Some(t) = t else { continue };
        let m = manager(dir.path());
        let o = open(&m, t).await;
        o.run(req("a", "create table t (id int primary key, v varchar(20)); insert into t values (1, 'x;y')")).await.unwrap();
        let r = o.run(req("a", "begin; update t set v = 'new' where id = 1")).await.unwrap();
        assert_eq!(r.tx.state, TxState::Active, "{e:?}");
        assert!(r.tx.since.is_some());
        assert_eq!(o.open_transactions(), 1);
        assert_eq!(cell(&o.run(req("b", "select v from t")).await.unwrap()), "x;y", "{e:?}: another tab does not see it");
        assert_eq!(cell(&o.run(req("a", "select v from t")).await.unwrap()), "new", "{e:?}");
        let r = o.run(req("a", "rollback; select v from t")).await.unwrap();
        assert_eq!((r.tx.state, cell(&r).as_str()), (TxState::None, "x;y"), "{e:?}");
        // Without autocommit a transaction begins by itself.
        let r = o.run(RunRequest { autocommit: false, ..req("a", "update t set v = 'manual'") }).await.unwrap();
        assert_eq!(r.tx.state, TxState::Active, "{e:?}");
        assert_eq!(cell(&o.run(req("b", "select v from t")).await.unwrap()), "x;y", "{e:?}");
        let r = o.run(req("a", "commit")).await.unwrap();
        assert_eq!(r.tx.state, TxState::None);
        assert_eq!(cell(&o.run(req("b", "select v from t")).await.unwrap()), "manual", "{e:?}");
        // Closing a tab rolls back.
        o.run(req("a", "begin; delete from t")).await.unwrap();
        o.close_tab("a");
        assert_eq!(cell(&o.run(req("b", "select count(*) from t")).await.unwrap()), "1", "{e:?}");
        // A script stops at the first error and says where.
        let r = o.run(req("b", "select 1; select nope from t; select 2")).await.unwrap();
        assert_eq!(r.results.len(), 2);
        assert_eq!(r.results[1].error.as_ref().unwrap().kind, Kind::Database);
        let r = o.run(RunRequest { stop_on_error: false, ..req("b", "select nope from t; select 2") }).await.unwrap();
        assert_eq!(cell(&r), "2");
        m.disconnect("test").await;
        assert_eq!(o.run(req("b", "select 1")).await.unwrap_err().kind, Kind::ConnectionLost, "{e:?}");
        drop(keep);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn limits_and_read_only() {
    let Some((t, _s)) = pg_database("limits").await else { return };
    let dir = tempfile::tempdir().unwrap();
    let m = manager(dir.path());
    let slow = Profile { query_timeout_secs: 1, max_connections: 1, ..t.profile.clone() };
    let o = open(&m, Target { profile: slow, ..t.clone() }).await;
    let r = o.run(req("a", "select pg_sleep(20)")).await.unwrap();
    assert_eq!(r.results[0].error.as_ref().unwrap().kind, Kind::Timeout);
    assert!(r.results[0].duration_ms < 5000.0);
    assert_eq!(cell(&o.run(req("a", "select 5")).await.unwrap()), "5", "the session is still usable");
    assert_eq!(o.run(req("b", "select 1")).await.unwrap_err().kind, Kind::Exhausted);
    // Browsing has its own pool of the same size, and waits for a free connection.
    let db = o.db("");
    let first = db.lease().await.unwrap();
    let waiting = tokio::spawn(async move { db.lease().await.map(drop) });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!waiting.is_finished());
    drop(first);
    waiting.await.unwrap().unwrap();
    o.close_tab("a");

    let ro = open(&m, Target { profile: Profile { read_only: true, ..t.profile.clone() }, ..t.clone() }).await;
    assert!(ro.info.read_only);
    let r = ro.run(req("a", "create table x (i int)")).await.unwrap();
    assert_eq!(r.results[0].error.as_ref().unwrap().kind, Kind::ReadOnly);
    // Text inspection cannot see this one. The server refuses it.
    let r = ro.run(req("a", "select setval('pg_catalog.pg_class_oid_index'::regclass, 1)")).await.unwrap();
    assert!(r.results[0].error.is_some());
    let r = ro.run(req("a", "with x as (select 1) select * from x")).await.unwrap();
    assert_eq!(cell(&r), "1");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancels_and_survives_a_lost_connection() {
    let Some((t, mut admin)) = pg_database("lost").await else { return };
    let dir = tempfile::tempdir().unwrap();
    let m = manager(dir.path());
    let o = open(&m, t).await;
    let run = tokio::spawn({
        let o = o.clone();
        async move { o.run(req("a", "select pg_sleep(30); select 1")).await.unwrap() }
    });
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(o.run(req("a", "select 1")).await.unwrap_err().kind, Kind::Invalid, "one statement at a time");
    o.cancel_tab("a").await.unwrap();
    let r = run.await.unwrap();
    assert_eq!((r.results.len(), r.results[0].error.as_ref().unwrap().kind), (1, Kind::Cancelled));

    o.run(req("a", "create table t (i int); begin; insert into t values (1)")).await.unwrap();
    let pid = cell(&o.run(req("a", "select pg_backend_pid()")).await.unwrap());
    let run = tokio::spawn({
        let o = o.clone();
        async move { o.run(req("a", "select pg_sleep(30)")).await.unwrap() }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    admin.run(&format!("select pg_terminate_backend({pid})"), 1).await.unwrap();
    let r = run.await.unwrap();
    let e = r.results[0].error.as_ref().unwrap();
    assert_eq!((e.kind, r.tx.state), (Kind::ConnectionLost, TxState::None));
    assert!(e.hint.as_ref().unwrap().contains("rolls it back"), "{e:?}");
    // The next statement gets a new session, on request only.
    assert_eq!(cell(&o.run(req("a", "select count(*) from t")).await.unwrap()), "0");
}

fn source(p: &Path, format: FileFormat) -> Source {
    Source {
        path: p.display().to_string(),
        format,
        delimiter: ",".into(),
        header: true,
        encoding: String::new(),
        null_text: "∅".into(),
        sheet: String::new(),
    }
}

/// Exports a table with awkward values in every format, imports it again, and compares.
#[tokio::test(flavor = "multi_thread")]
async fn files_keep_every_value() {
    for e in [Engine::Postgres, Engine::Mysql, Engine::Sqlite] {
        let dir = tempfile::tempdir().unwrap();
        let mut keep = None;
        let t = match e {
            Engine::Postgres => pg_database("files").await,
            Engine::Mysql => mysql_database("files").await,
            _ => {
                let (d, t) = sqlite_file();
                keep = Some(d);
                let s = adapter(e).connect(&t).await.unwrap();
                Some((t, s))
            }
        };
        let Some((_t, mut s)) = t else { continue };
        let s = &mut *s;
        let (num, bin, schema) = match e {
            Engine::Postgres => ("numeric", "bytea", "public"),
            Engine::Mysql => ("decimal(60,20)", "blob", "files"),
            _ => ("text", "blob", "main"),
        };
        let bytes = if e == Engine::Postgres { "'\\x00ff27'::bytea" } else { "X'00ff27'" };
        for name in ["src", "dst"] {
            script(e, s, &format!("create table {name} (id bigint primary key, t text, n {num}, b {bin}, d date)")).await;
        }
        let big = "12345678901234567890123.45678901234567890000";
        script(e, s, &format!("insert into src values (1, 'a,\"b\"''; ü\nline', '{big}', {bytes}, '2024-02-29'), (2, null, null, null, null), (9007199254740993, '', '0.1', null, null)")).await;
        let a = adapter(e);
        let src = table(&*a, s, schema, "src").await.unwrap();
        let dst = table(&*a, s, schema, "dst").await.unwrap();
        let (sql, params, _) = bakudb_core::data::select_all(e, &src, &Default::default()).unwrap();
        let want = s.fetch(&sql, &params).await.unwrap();
        for format in [FileFormat::Csv, FileFormat::Json, FileFormat::Jsonl, FileFormat::Xlsx, FileFormat::Sql] {
            let file = dir.path().join("out");
            let o = ExportOptions { format, null_text: "∅".into(), table: "dst".into(), ..Default::default() };
            let done = export::query(&Job::quiet(), e, s, &sql, &params, &o, &file).await.unwrap();
            assert_eq!(done.rows, 3);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "no temporary file is left");
            if format == FileFormat::Sql {
                let r = script::run_file(
                    &Job::quiet(),
                    e,
                    s,
                    &file,
                    &ScriptOptions { encoding: String::new(), single_transaction: true, stop_on_error: true },
                )
                .await
                .unwrap();
                assert!(r.errors.is_empty(), "{e:?} {:?}", r.errors);
            } else {
                let mapping = (0..5).map(|n| Mapping { source: n, column: src.columns[n].name.clone() }).collect();
                let o = ImportOptions { mapping, batch: 2, all_or_nothing: true, skip_errors: false };
                let r = import::run(&Job::quiet(), e, s, &dst, source(&file, format), &o).await.unwrap();
                assert!(r.stopped.is_none(), "{e:?} {format:?} {:?}", r.stopped);
                assert_eq!(r.inserted, 3);
            }
            let mut got = s.fetch(&sql.replace("src", "dst"), &params).await.unwrap();
            if format == FileFormat::Xlsx {
                // Spreadsheets have no empty text.
                assert_eq!(got[2][1], Cell::Null);
                got[2][1] = Cell::Text(String::new());
            }
            assert_eq!(got, want, "{e:?} {format:?}");
            s.exec("delete from dst", &[]).await.unwrap();
        }
        drop(keep);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn imports_report_bad_rows() {
    let Some((_t, mut s)) = pg_database("badrows").await else { return };
    let s = &mut *s;
    let e = Engine::Postgres;
    script(e, s, "create table t (id int primary key, n int not null)").await;
    let t = table(&*adapter(e), s, "public", "t").await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("in.csv");
    std::fs::write(&file, "id;n\n1;10\n2;20\n3;x\n4;40\n4;41\n5;50\n").unwrap();
    let src = || Source { delimiter: ";".into(), ..source(&file, FileFormat::Csv) };
    let o = |all_or_nothing, skip_errors| ImportOptions {
        mapping: vec![Mapping { source: 0, column: "id".into() }, Mapping { source: 1, column: "n".into() }],
        batch: 2,
        all_or_nothing,
        skip_errors,
    };
    let r = import::run(&Job::quiet(), e, s, &t, src(), &o(true, false)).await.unwrap();
    assert_eq!((r.inserted, r.partial), (0, false));
    assert!(r.stopped.unwrap().message.starts_with("Row 3"));
    assert_eq!(s.fetch("select count(*)::text from t", &[]).await.unwrap()[0][0].text(), Some("0"));
    let r = import::run(&Job::quiet(), e, s, &t, src(), &o(false, false)).await.unwrap();
    assert_eq!((r.inserted, r.partial), (2, true));
    s.exec("delete from t", &[]).await.unwrap();
    let r = import::run(&Job::quiet(), e, s, &t, src(), &o(true, true)).await.unwrap();
    assert_eq!((r.inserted, r.skipped, r.errors[0].0, r.errors[1].0), (4, 2, 3, 5));
    let p = import::preview(src()).await.unwrap();
    assert_eq!((p.columns, p.rows.len()), (vec!["id".to_string(), "n".into()], 6));
    // A wrong encoding is noticed instead of replacing characters.
    std::fs::write(&file, b"id;n\n1;\xe9\n").unwrap();
    assert!(import::preview(src()).await.is_err());
    let p = import::preview(Source { encoding: "windows-1252".into(), ..src() }).await.unwrap();
    assert_eq!(p.rows[0][1].as_deref(), Some("é"));
}

#[tokio::test(flavor = "multi_thread")]
async fn exports_can_be_cancelled() {
    let Some((_t, mut s)) = pg_database("cancelled").await else { return };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("big.csv");
    std::fs::write(&file, "old").unwrap();
    let job = Job::quiet();
    let stop = job.stop.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(500)).await;
        stop.cancel();
    });
    let r = export::query(
        &job,
        Engine::Postgres,
        &mut *s,
        "select g from generate_series(1, 2000000000) g",
        &[],
        &ExportOptions::default(),
        &file,
    )
    .await;
    assert_eq!(r.unwrap_err().kind, Kind::Cancelled);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "old", "the existing file is untouched");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    // A failing query must not leave a file either.
    let r = export::query(
        &Job::quiet(),
        Engine::Postgres,
        &mut *s,
        "select 1 / (100000 - g) from generate_series(1, 200000) g",
        &[],
        &ExportOptions::default(),
        &file,
    )
    .await;
    assert!(r.is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "old");
}

/// The output of a real `pg_dump`, COPY data included
#[tokio::test(flavor = "multi_thread")]
async fn runs_a_plain_dump() {
    let Some((t, mut s)) = pg_database("dumped").await else { return };
    let e = Engine::Postgres;
    script(e, &mut *s, "create type mood as enum ('a;b', 'c'); create table t (id int generated always as identity primary key, v text, m mood); insert into t (v, m) values ('tab\there; \\ back', 'a;b'), (null, 'c'); create function f() returns int language plpgsql as $$ begin return 1; end; $$").await;
    let srv = postgres().unwrap();
    let file = srv.dir.join("plain.sql");
    let out = std::process::Command::new(srv.bin.join("pg_dump"))
        .args(["-h", "127.0.0.1", "-U", "postgres", "-d", "dumped", "-p", &t.profile.port.to_string(), "-f"])
        .arg(&file)
        .env("PGPASSWORD", PASSWORD)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let (_, mut fresh) = pg_database("undumped").await.unwrap();
    let o = ScriptOptions { encoding: String::new(), single_transaction: true, stop_on_error: true };
    let r = script::run_file(&Job::quiet(), e, &mut *fresh, &file, &o).await.unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    let q = "select id::text, v, m::text, public.f()::text from public.t order by id";
    assert_eq!(fresh.fetch(q, &[]).await.unwrap(), s.fetch(q, &[]).await.unwrap());
    // Running it again fails, and changes nothing.
    let r = script::run_file(&Job::quiet(), e, &mut *fresh, &file, &o).await.unwrap();
    assert_eq!((r.statements, r.failed, r.partial), (0, 1, false));
}
