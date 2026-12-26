//! Starts throwaway database servers. They listen on loopback, keep their data in a temporary
//! folder, and stop when the test process ends, even if it crashes.
//!
//! The programs are looked up in the folder named by an environment variable, then in PATH:
//! BAKUDB_TEST_PG, BAKUDB_TEST_MYSQL, BAKUDB_TEST_REDIS, BAKUDB_TEST_MONGO.
//! BAKUDB_TEST_MARIADB makes the MySQL tests use MariaDB instead.
//! Without a server the tests are skipped, unless BAKUDB_TEST_REQUIRE is set.
#![allow(dead_code)]

use bakudb_core::{
    adapter::{Adapter, Session, Target, for_engine},
    config::{Profile, TlsConfig, TlsMode},
    manager::{Manager, RunRequest, ScriptResult},
    model::{Cell, Engine},
    ssh::KnownHosts,
};
use std::{
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub struct Server {
    pub port: u16,
    pub dir: PathBuf,
    pub bin: PathBuf,
}

pub const PASSWORD: &str = "p@ss 'w\\ord";

pub fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port()
}

pub fn find(var: &str, program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs = std::env::var_os(var).map(PathBuf::from).into_iter().chain(std::env::split_paths(&path));
    let found = dirs.find(|d| d.join(program).is_file());
    if found.is_none() {
        assert!(std::env::var_os("BAKUDB_TEST_REQUIRE").is_none(), "{program} was not found. Set {var}.");
        eprintln!("SKIPPED: {program} was not found. Set {var} to run this test.");
    }
    found
}

fn run(c: &mut Command) {
    let out = c.output().unwrap();
    assert!(out.status.success(), "{c:?}\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}

/// The shell outlives a crash of the test process: when its input closes, it stops the server.
pub fn supervise(dir: &Path, program: &Path, args: &[String], port: u16) {
    // PostgreSQL gets a signal it can handle. Killed outright, it would leave its shared memory behind, and macOS
    // allows only 32 such segments.
    let script = r#"dir="$1"; shift; "$@" >"$dir/server.log" 2>&1 & pid=$!; echo $pid >"$dir/pid"; cat >/dev/null
        case "$1" in */postgres) kill -QUIT $pid;; *) kill -9 $pid;; esac
        (sleep 10; kill -9 $pid) 2>/dev/null & guard=$!
        wait $pid 2>/dev/null; kill $guard 2>/dev/null; rm -rf "$dir""#;
    let child = Command::new("sh")
        .arg("-c")
        .arg(script)
        .arg("sh")
        .arg(dir)
        .arg(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    // Leaked on purpose. The pipe closes when the process ends.
    std::mem::forget(child);
    let until = Instant::now() + Duration::from_secs(40);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        // A server that already ended will not start by waiting.
        let gone = std::fs::read_to_string(dir.join("pid"))
            .is_ok_and(|p| !Command::new("kill").args(["-0", p.trim()]).stderr(Stdio::null()).status().unwrap().success());
        assert!(
            !gone && Instant::now() < until,
            "The server did not start:\n{}",
            std::fs::read_to_string(dir.join("server.log")).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A folder that is short enough for Unix sockets
pub fn temp() -> PathBuf {
    tempfile::Builder::new().prefix("bkdb").tempdir_in("/tmp").unwrap().keep()
}

/// Writes ca.pem, server.pem, server.key and a second, unrelated ca-other.pem.
pub fn certificates(dir: &Path) {
    use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
    let ca = |name: &str| {
        let key = KeyPair::generate().unwrap();
        let mut p = CertificateParams::new(vec![]).unwrap();
        p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        p.distinguished_name.push(rcgen::DnType::CommonName, name);
        let cert = p.self_signed(&key).unwrap();
        (cert.pem(), Issuer::new(p, key))
    };
    let (pem, issuer) = ca("BakuDB test CA");
    std::fs::write(dir.join("ca.pem"), pem).unwrap();
    std::fs::write(dir.join("ca-other.pem"), ca("Another CA").0).unwrap();
    let key = KeyPair::generate().unwrap();
    let cert = CertificateParams::new(vec!["localhost".into()]).unwrap().signed_by(&key, &issuer).unwrap();
    std::fs::write(dir.join("server.pem"), cert.pem()).unwrap();
    std::fs::write(dir.join("server.key"), key.serialize_pem()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("server.key"), std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

pub fn postgres() -> Option<&'static Server> {
    static S: OnceLock<Option<Server>> = OnceLock::new();
    S.get_or_init(|| {
        bakudb_core::tls::install_provider();
        let bin = find("BAKUDB_TEST_PG", "initdb")?;
        let (dir, port) = (temp(), free_port());
        certificates(&dir);
        std::fs::write(dir.join("pw"), PASSWORD).unwrap();
        let data = dir.join("data");
        run(Command::new(bin.join("initdb"))
            .args(["-U", "postgres", "-A", "scram-sha-256", "-E", "UTF8", "--no-locale", "--no-sync", "--pwfile"])
            .arg(dir.join("pw"))
            .arg("-D")
            .arg(&data));
        let set = |k: &str, v: String| ["-c".to_string(), format!("{k}={v}")];
        let mut args = vec!["-D".to_string(), data.display().to_string()];
        for (k, v) in [
            ("listen_addresses", "127.0.0.1".to_string()),
            ("port", port.to_string()),
            ("unix_socket_directories", dir.display().to_string()),
            ("fsync", "off".into()),
            ("ssl", "on".into()),
            ("ssl_cert_file", dir.join("server.pem").display().to_string()),
            ("ssl_key_file", dir.join("server.key").display().to_string()),
            ("shared_preload_libraries", "pg_stat_statements".into()),
            ("max_connections", "60".into()),
        ] {
            args.extend(set(k, v));
        }
        supervise(&dir, &bin.join("postgres"), &args, port);
        // The port opens before the server accepts logins.
        while !Command::new(bin.join("pg_isready")).args(["-q", "-h", "127.0.0.1", "-p", &port.to_string()]).status().unwrap().success() {
            std::thread::sleep(Duration::from_millis(50));
        }
        Some(Server { port, dir, bin })
    })
    .as_ref()
}

/// The engine behind `mysql()`
pub fn my() -> Engine {
    if std::env::var_os("BAKUDB_TEST_MARIADB").is_some() { Engine::Mariadb } else { Engine::Mysql }
}

/// A MySQL or MariaDB server
pub fn mysql() -> Option<&'static Server> {
    static S: OnceLock<Option<Server>> = OnceLock::new();
    S.get_or_init(|| {
        bakudb_core::tls::install_provider();
        let maria = my() == Engine::Mariadb;
        let program = if maria { "mariadbd" } else { "mysqld" };
        let bin = find(if maria { "BAKUDB_TEST_MARIADB" } else { "BAKUDB_TEST_MYSQL" }, program)?;
        let (dir, port) = (temp(), free_port());
        certificates(&dir);
        let data = dir.join("data");
        let init = dir.join("init.sql");
        std::fs::write(
            &init,
            format!("ALTER USER 'root'@'localhost' IDENTIFIED BY '{0}';\nCREATE USER 'root'@'127.0.0.1' IDENTIFIED BY '{0}';\nGRANT ALL ON *.* TO 'root'@'127.0.0.1' WITH GRANT OPTION;\n", PASSWORD.replace('\\', "\\\\").replace('\'', "''")),
        )
        .unwrap();
        let data_dir = format!("--datadir={}", data.display());
        if maria {
            let base = bin.parent().unwrap();
            // The archives for Linux keep it in a folder of its own.
            let install = [&bin, &base.join("scripts")].map(|d| d.join("mariadb-install-db")).into_iter().find(|p| p.exists());
            run(Command::new(install.expect("mariadb-install-db"))
                .args(["--no-defaults", "--auth-root-authentication-method=normal", "--skip-test-db"])
                .args([format!("--basedir={}", base.display()), data_dir]));
        } else {
            run(Command::new(bin.join("mysqld")).args(["--no-defaults", "--initialize-insecure"]).arg(data_dir));
        }
        let mut args = vec![
            "--no-defaults".to_string(),
            format!("--datadir={}", data.display()),
            format!("--port={port}"),
            "--bind-address=127.0.0.1".into(),
            format!("--socket={}", dir.join("s").display()),
            format!("--init-file={}", init.display()),
            format!("--ssl-ca={}", dir.join("ca.pem").display()),
            format!("--ssl-cert={}", dir.join("server.pem").display()),
            format!("--ssl-key={}", dir.join("server.key").display()),
        ];
        if !maria {
            args.push("--mysqlx=OFF".into());
        }
        supervise(&dir, &bin.join(program), &args, port);
        Some(Server { port, dir, bin })
    })
    .as_ref()
}

pub fn adapter(e: Engine) -> Arc<dyn Adapter> {
    for_engine(e).unwrap()
}

pub fn profile(e: Engine, s: &Server, database: &str) -> Profile {
    Profile {
        id: "test".into(),
        engine: e,
        host: "localhost".into(),
        port: s.port,
        database: database.into(),
        username: if e == Engine::Postgres { "postgres" } else { "root" }.into(),
        tls: TlsConfig { mode: TlsMode::Verify, ca_file: Some(s.dir.join("ca.pem").display().to_string()), ..Default::default() },
        ..Default::default()
    }
}

pub fn target(p: Profile) -> Target {
    Target { profile: p, password: Some(Zeroizing::new(PASSWORD.into())), tunnel: None }
}

/// A new, empty database for one test
pub async fn pg_database(name: &str) -> Option<(Target, Box<dyn Session>)> {
    let s = postgres()?;
    let a = adapter(Engine::Postgres);
    let mut admin = a.connect(&target(profile(Engine::Postgres, s, "postgres"))).await.unwrap();
    // Creating databases in parallel fights over template1.
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = LOCK.lock().await;
    admin.exec(&format!("CREATE DATABASE {name}"), &[]).await.unwrap();
    let t = target(profile(Engine::Postgres, s, name));
    let session = a.connect(&t).await.unwrap();
    Some((t, session))
}

pub async fn mysql_database(name: &str) -> Option<(Target, Box<dyn Session>)> {
    let s = mysql()?;
    let a = adapter(my());
    let mut admin = a.connect(&target(profile(my(), s, ""))).await.unwrap();
    admin.exec(&format!("CREATE DATABASE {name}"), &[]).await.unwrap();
    let t = target(profile(my(), s, name));
    let session = a.connect(&t).await.unwrap();
    Some((t, session))
}

pub fn sqlite_file() -> (tempfile::TempDir, Target) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("test.db");
    drop(bakudb_core::sqlite::open_plain(&file, false, true).unwrap());
    let p = Profile { id: "test".into(), engine: Engine::Sqlite, file: file.display().to_string(), ..Default::default() };
    (dir, Target { profile: p, password: None, tunnel: None })
}

/// Runs every statement of a script.
pub async fn script(e: Engine, s: &mut dyn Session, sql: &str) {
    for st in bakudb_core::sql::split(e, sql) {
        s.run(&st.text, 100).await.unwrap_or_else(|x| panic!("{x:?}\n{}", st.text));
    }
}

pub fn redis() -> Option<&'static Server> {
    static S: OnceLock<Option<Server>> = OnceLock::new();
    S.get_or_init(|| {
        bakudb_core::tls::install_provider();
        let bin = find("BAKUDB_TEST_REDIS", "redis-server")?;
        let (dir, port) = (temp(), free_port());
        certificates(&dir);
        // Quotes and spaces are fine in the file, but not on the command line of older versions.
        std::fs::write(
            dir.join("conf"),
            format!(
                "port {port}\nbind 127.0.0.1\nsave \"\"\ndir {}\nrequirepass \"{}\"\nunixsocket {}\n",
                dir.display(),
                PASSWORD.replace('\\', "\\\\"),
                dir.join("s").display()
            ),
        )
        .unwrap();
        supervise(&dir, &bin.join("redis-server"), &[dir.join("conf").display().to_string()], port);
        Some(Server { port, dir, bin })
    })
    .as_ref()
}

pub fn mongo() -> Option<&'static Server> {
    static S: OnceLock<Option<Server>> = OnceLock::new();
    S.get_or_init(|| {
        bakudb_core::tls::install_provider();
        let bin = find("BAKUDB_TEST_MONGO", "mongod")?;
        let (dir, port) = (temp(), free_port());
        certificates(&dir);
        std::fs::create_dir(dir.join("data")).unwrap();
        let args = [
            "--dbpath",
            &dir.join("data").display().to_string(),
            "--port",
            &port.to_string(),
            "--bind_ip",
            "127.0.0.1",
            "--auth",
            "--nounixsocket",
        ]
        .map(String::from);
        supervise(&dir, &bin.join("mongod"), &args, port);
        Some(Server { port, dir, bin })
    })
    .as_ref()
}

/// Ends TLS in front of a server that has none. Returns its port.
pub async fn tls_proxy(dir: &Path, to: u16) -> u16 {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
    let cert = CertificateDer::pem_file_iter(dir.join("server.pem")).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    let key = PrivateKeyDer::from_pem_file(dir.join("server.key")).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(cert, key)
        .unwrap();
    let accept = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            let accept = accept.clone();
            tokio::spawn(async move {
                let Ok(mut s) = accept.accept(s).await else { return };
                let mut up = tokio::net::TcpStream::connect(("127.0.0.1", to)).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut s, &mut up).await;
            });
        }
    });
    port
}

pub fn manager(dir: &Path) -> Arc<Manager> {
    Arc::new(Manager::new(KnownHosts { app_file: dir.join("known_hosts"), user_file: None }))
}

pub fn req(tab: &str, sql: &str) -> RunRequest {
    RunRequest {
        tab: tab.into(),
        database: String::new(),
        schema: None,
        sql: sql.into(),
        params: Default::default(),
        limit: 100,
        autocommit: true,
        stop_on_error: true,
    }
}
pub fn cell(r: &ScriptResult) -> String {
    let last = r.results.last().unwrap();
    match &last.output.as_ref().unwrap_or_else(|| panic!("{:?}", last.error)).rows[0][0] {
        Cell::Text(s) => s.clone(),
        c => format!("{c:?}"),
    }
}
