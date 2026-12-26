//! Backups with the database's own tools, and restoring them.
//!
//! Passwords reach the tools through a private temporary file, never through arguments or the environment.

use crate::{
    adapter::{Chunk, Session, Target, for_engine},
    config::{TlsMode, expand_home},
    ddl,
    error::{Error, Kind, Result},
    job::Job,
    model::*,
    script::{self, ScriptOptions},
    sql::{dialect::list, ident, qualified},
    sqlite::open_plain,
};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tempfile::NamedTempFile;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tool {
    pub name: String,
    pub path: PathBuf,
    /// What `--version` printed
    pub version: String,
    pub major: u32,
    pub mariadb: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Content {
    #[default]
    Full,
    SchemaOnly,
    DataOnly,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BackupOptions {
    pub content: Content,
    /// `custom` (PostgreSQL archive), `sql` or `sqlite` (a copy of the database)
    pub format: String,
    /// PostgreSQL: only these schemas
    pub schemas: Vec<String>,
    /// Only these tables, as schema and name
    pub tables: Vec<(String, String)>,
    /// Folder that is searched for the tools first
    pub tool_dir: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RestoreOptions {
    pub content: Content,
    /// Archives: delete objects of the backup before they are created again
    pub clean: bool,
    pub no_owner: bool,
    pub no_privileges: bool,
    pub single_transaction: bool,
    pub stop_on_error: bool,
    pub encoding: String,
    pub tool_dir: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupDone {
    pub bytes: u64,
    pub tool: String,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Restored {
    pub statements: Option<u64>,
    pub errors: Vec<String>,
    /// Some of the backup was restored although something failed.
    pub partial: bool,
    pub notes: Vec<String>,
}

/// What a backup file contains, before anything is restored
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inspection {
    /// `custom`, `sql` or `sqlite`
    pub format: String,
    pub engine: Option<Engine>,
    pub bytes: u64,
    /// Lines about the origin of the file
    pub about: Vec<String>,
    /// Contents of an archive or database, or the first statements of a script
    pub entries: Vec<String>,
    pub more: bool,
}

// ---- finding tools ----

fn children(dir: &str, prefix: &str, rest: &str) -> Vec<PathBuf> {
    let Ok(list) = std::fs::read_dir(dir) else { return vec![] };
    list.flatten().filter(|e| e.file_name().to_string_lossy().starts_with(prefix)).map(|e| e.path().join(rest)).collect()
}

/// Apps started from a desktop often have a short PATH, so the usual folders are searched too.
fn folders(own: Option<&str>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = own.filter(|d| !d.trim().is_empty()).map(expand_home).into_iter().collect();
    dirs.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
    if cfg!(target_os = "macos") {
        for base in ["/opt/homebrew", "/usr/local"] {
            dirs.push(format!("{base}/bin").into());
            for p in ["libpq", "postgresql", "mysql", "mariadb"] {
                dirs.extend(children(&format!("{base}/opt"), p, "bin"));
            }
        }
        dirs.extend(children("/Applications/Postgres.app/Contents/Versions", "", "bin"));
        dirs.extend(children("/Library/PostgreSQL", "", "bin"));
        dirs.push("/usr/local/mysql/bin".into());
    } else if cfg!(windows) {
        for base in ["C:\\Program Files\\PostgreSQL", "C:\\Program Files\\MySQL"] {
            dirs.extend(children(base, "", "bin"));
        }
        dirs.extend(children("C:\\Program Files", "MariaDB", "bin"));
    } else {
        dirs.extend(["/usr/bin".into(), "/usr/local/bin".into()]);
        dirs.extend(children("/usr/lib/postgresql", "", "bin"));
        dirs.extend(children("/usr", "pgsql-", "bin"));
    }
    // A relative folder would run whatever lies in the current one.
    dirs.retain(|d| d.is_absolute());
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|d| seen.insert(d.clone()));
    dirs
}

/// `pg_dump (PostgreSQL) 18.1`, `mysqldump  Ver 8.4.6 for …`, `mariadb-dump from 11.4.2-MariaDB`
fn major(version: &str) -> u32 {
    version
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == ',')
        .filter(|w| {
            w.starts_with(|c: char| c.is_ascii_digit()) && w.contains('.') || w.contains("devel") || w.contains("beta") || w.contains("rc")
        })
        .find_map(|w| w.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
        .unwrap_or(0)
}

fn command(program: &Path) -> Command {
    let mut c = Command::new(program);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
    // Settings of the user's shell must not redirect a backup to another server.
    for (k, _) in std::env::vars_os() {
        let k = k.to_string_lossy().into_owned();
        if k.starts_with("PG") || k.starts_with("MYSQL_") || k.starts_with("MARIADB_") {
            c.env_remove(k);
        }
    }
    // An AppImage points this to its own libraries, which do not fit the system's programs.
    if std::env::var_os("APPDIR").is_some() {
        c.env_remove("LD_LIBRARY_PATH");
    }
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // no console window
    c
}

/// All copies of the named programs that run, newest first
pub async fn tools(names: &[&str], own: Option<&str>) -> Vec<Tool> {
    let mut found = Vec::new();
    for dir in folders(own) {
        for name in names {
            let path = dir.join(if cfg!(windows) { format!("{name}.exe") } else { name.to_string() });
            if !path.is_file() {
                continue;
            }
            let mut c = command(&path);
            c.arg("--version").stdout(Stdio::piped());
            if let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(5), c.output()).await
                && out.status.success()
            {
                let version = String::from_utf8_lossy(&out.stdout).trim().to_string();
                found.push(Tool { name: name.to_string(), major: major(&version), mariadb: version.contains("MariaDB"), version, path });
            }
        }
    }
    found.sort_by_key(|t| std::cmp::Reverse(t.major));
    found
}

fn names(e: Engine) -> &'static [&'static str] {
    match e {
        Engine::Postgres => &["pg_dump", "pg_restore"],
        Engine::Mysql => &["mysqldump", "mariadb-dump"],
        Engine::Mariadb => &["mariadb-dump", "mysqldump"],
        _ => &[],
    }
}
/// The tools an engine needs for backups
pub async fn tools_for(e: Engine, own: Option<&str>) -> Vec<Tool> {
    tools(names(e), own).await
}

async fn pg_tool(name: &str, own: Option<&str>, server: u32) -> Result<Tool> {
    let list = tools(&[name], own).await;
    let hint = "Install the PostgreSQL client tools of that version, or choose their folder in the settings.";
    let newest = list.first().ok_or_else(|| Error::new(Kind::NotFound, format!("{name} was not found on this computer.")).hint(hint))?;
    if newest.major < server {
        return Err(Error::unsupported(format!(
            "{name} {} is older than the server, version {server}, and refuses to work with it.",
            newest.major
        ))
        .hint(hint));
    }
    // The closest version writes files that the server can surely read back.
    Ok(list.iter().rev().find(|t| t.major >= server).unwrap_or(newest).clone())
}

fn private_file(text: &str) -> Result<NamedTempFile> {
    // Temporary files are readable by their owner only.
    let mut f = tempfile::Builder::new().prefix("bakudb-").tempfile()?;
    f.write_all(text.as_bytes())?;
    f.flush()?;
    Ok(f)
}

// ---- PostgreSQL ----

fn pg_environment(c: &mut Command, t: &Target, tool: &Tool, notes: &mut Vec<String>) -> Result<Option<NamedTempFile>> {
    let p = &t.profile;
    let (address, port) = t.address();
    let host = p.socket.clone().unwrap_or_else(|| p.host.clone());
    c.env("PGHOST", &host).env("PGPORT", port.to_string()).env("PGDATABASE", if p.database.is_empty() { &p.username } else { &p.database });
    c.env("PGUSER", &p.username).env("PGCONNECT_TIMEOUT", p.connect_timeout_secs.to_string()).env("PGAPPNAME", "BakuDB");
    if t.tunnel.is_some() {
        // The name of the real host is still used for the certificate.
        c.env("PGHOSTADDR", address);
    }
    let mode = match p.tls.mode {
        _ if p.socket.is_some() => "disable",
        TlsMode::Disable => "disable",
        TlsMode::Prefer => "prefer",
        TlsMode::Require => "require",
        TlsMode::VerifyCa => "verify-ca",
        TlsMode::Verify => "verify-full",
    };
    c.env("PGSSLMODE", mode);
    if mode.starts_with("verify") {
        match &p.tls.ca_file {
            Some(ca) => drop(c.env("PGSSLROOTCERT", expand_home(ca))),
            None if tool.major >= 16 => {
                c.env("PGSSLROOTCERT", "system").env("PGSSLMODE", "verify-full");
            }
            None => {
                return Err(Error::unsupported(format!(
                    "{} {} cannot check certificates against the system's list.",
                    tool.name, tool.major
                ))
                .hint("Install version 16 or newer of the client tools, or choose the CA file of the server in the connection profile."));
            }
        }
        if mode == "verify-ca" && p.tls.ca_file.is_none() {
            notes.push("The tool also checked the host name, because it uses the system's certificates.".into());
        }
    }
    if let (Some(cert), Some(key)) = (&p.tls.cert_file, &p.tls.key_file) {
        c.env("PGSSLCERT", expand_home(cert)).env("PGSSLKEY", expand_home(key));
    }
    let Some(pw) = &t.password else { return Ok(None) };
    let field = |s: &str| s.replace('\\', "\\\\").replace(':', "\\:");
    if pw.contains(['\n', '\r']) {
        return Err(Error::unsupported("The PostgreSQL tools cannot use a password that contains a line break."));
    }
    let file = private_file(&format!("*:*:*:*:{}\n", field(pw)))?;
    c.env("PGPASSFILE", file.path());
    Ok(Some(file))
}

/// A pattern that matches exactly this name
fn pg_pattern(schema: &str, table: Option<&str>) -> String {
    let q = |s: &str| ident(Engine::Postgres, s);
    table.map_or_else(|| q(schema), |t| format!("{}.{}", q(schema), q(t)))
}

async fn pg_dump(job: &Job, t: &Target, server: u32, o: &BackupOptions, file: &Path) -> Result<BackupDone> {
    let tool = pg_tool("pg_dump", o.tool_dir.as_deref(), server).await?;
    let mut done = BackupDone { tool: tool.version.clone(), ..Default::default() };
    let mut c = command(&tool.path);
    let _secret = pg_environment(&mut c, t, &tool, &mut done.notes)?;
    c.arg("--no-password").arg("--verbose").arg("--file").arg(file);
    c.arg(if o.format == "sql" { "--format=plain" } else { "--format=custom" });
    match o.content {
        Content::Full => {}
        Content::SchemaOnly => drop(c.arg("--schema-only")),
        Content::DataOnly => drop(c.arg("--data-only")),
    }
    for s in &o.schemas {
        c.arg(format!("--schema={}", pg_pattern(s, None)));
    }
    for (s, n) in &o.tables {
        c.arg(format!("--table={}", pg_pattern(s, Some(n))));
    }
    run(job, c, &tool, Some(file)).await?;
    Ok(done)
}

// ---- MySQL and MariaDB ----

fn mysql_options(t: &Target, tool: &Tool, notes: &mut Vec<String>) -> Result<NamedTempFile> {
    let p = &t.profile;
    let q = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let (host, port) = t.address();
    let mut s = String::from("[client]\n");
    let mut put = |k: &str, v: &str| s.push_str(&format!("{k}={}\n", q(v)));
    put("user", &p.username);
    if let Some(pw) = &t.password {
        if pw.contains(['\n', '\r']) {
            return Err(Error::unsupported("The backup tool cannot use a password that contains a line break."));
        }
        put("password", pw);
    }
    match &p.socket {
        Some(sock) => put("socket", sock),
        None => {
            put("host", host);
            put("port", &port.to_string());
            put("protocol", "tcp");
        }
    }
    let mut mode = if p.socket.is_some() { TlsMode::Disable } else { p.tls.mode };
    if matches!(mode, TlsMode::Verify | TlsMode::VerifyCa) && p.tls.ca_file.is_none() {
        return Err(Error::unsupported(format!("{} cannot check certificates against the system's list.", tool.name))
            .hint("Choose the CA file of the server in the connection profile."));
    }
    if mode == TlsMode::Verify && t.tunnel.is_some() {
        mode = TlsMode::VerifyCa;
        notes.push("Through the tunnel the tool checked the certificate, but not the host name in it.".into());
    }
    if let Some(ca) = &p.tls.ca_file {
        put("ssl-ca", &expand_home(ca).to_string_lossy());
    }
    if let (Some(cert), Some(key)) = (&p.tls.cert_file, &p.tls.key_file) {
        put("ssl-cert", &expand_home(cert).to_string_lossy());
        put("ssl-key", &expand_home(key).to_string_lossy());
    }
    if tool.mariadb {
        s.push_str(match mode {
            TlsMode::Disable => "skip-ssl\n",
            TlsMode::Prefer => "",
            TlsMode::Verify => "ssl\nssl-verify-server-cert\n",
            TlsMode::Require => "ssl\ndisable-ssl-verify-server-cert\n",
            TlsMode::VerifyCa => {
                return Err(Error::unsupported("The MariaDB tool cannot check a certificate without its host name.")
                    .hint("Use a direct connection with full certificate checks, or MySQL's mysqldump."));
            }
        });
    } else {
        s.push_str(match mode {
            TlsMode::Disable => "ssl-mode=DISABLED\n",
            TlsMode::Prefer => "ssl-mode=PREFERRED\n",
            TlsMode::Require => "ssl-mode=REQUIRED\n",
            TlsMode::VerifyCa => "ssl-mode=VERIFY_CA\n",
            TlsMode::Verify => "ssl-mode=VERIFY_IDENTITY\n",
        });
    }
    private_file(&s)
}

async fn mysql_dump(job: &Job, t: &Target, e: Engine, o: &BackupOptions, file: &Path) -> Result<BackupDone> {
    let list = tools(names(e), o.tool_dir.as_deref()).await;
    let tool = list.iter().find(|x| x.mariadb == (e == Engine::Mariadb)).or(list.first()).cloned().ok_or_else(|| {
        Error::new(Kind::NotFound, "Neither mysqldump nor mariadb-dump was found on this computer.")
            .hint("Install the MySQL or MariaDB client tools, or choose their folder in the settings.")
    })?;
    let mut done = BackupDone { tool: tool.version.clone(), ..Default::default() };
    let options = mysql_options(t, &tool, &mut done.notes)?;
    let mut c = command(&tool.path);
    // It has to be the first argument.
    let mut first = std::ffi::OsString::from("--defaults-file=");
    first.push(options.path());
    c.arg(first);
    // One consistent state of InnoDB tables, without locking them
    c.args(["--single-transaction", "--quick", "--hex-blob", "--default-character-set=utf8mb4", "--no-tablespaces", "--verbose"]);
    if !tool.mariadb {
        c.args(["--set-gtid-purged=OFF", "--column-statistics=0"]);
    }
    match o.content {
        Content::Full => drop(c.args(["--routines", "--events", "--triggers"])),
        Content::SchemaOnly => drop(c.args(["--routines", "--events", "--triggers", "--no-data"])),
        Content::DataOnly => drop(c.args(["--no-create-info", "--skip-triggers"])),
    }
    let mut out = std::ffi::OsString::from("--result-file=");
    out.push(file);
    c.arg(out).arg("--");
    c.arg(&t.profile.database);
    if let Some((s, _)) = o.tables.iter().find(|(s, _)| s != &t.profile.database) {
        return Err(Error::invalid(format!("One backup covers one database. “{s}” is another one.")));
    }
    c.args(o.tables.iter().map(|x| &x.1));
    if t.profile.database.is_empty() {
        return Err(Error::invalid("Choose the database to back up."));
    }
    run(job, c, &tool, Some(file)).await?;
    Ok(done)
}

// ---- running a tool ----

/// Runs until the tool ends or the job is cancelled. Returns the messages that are not just progress.
async fn run(job: &Job, mut c: Command, tool: &Tool, grows: Option<&Path>) -> Result<Vec<String>> {
    job.check()?;
    let mut child = c.spawn().map_err(|e| Error::new(Kind::Io, format!("{} could not be started: {e}", tool.path.display())))?;
    let mut lines = BufReader::new(child.stderr.take().expect("piped")).lines();
    let mut kept: Vec<String> = Vec::new();
    let mut last = String::new();
    let mut tick = tokio::time::interval(Duration::from_millis(400));
    let mut open = true;
    let size = || grows.and_then(|f| std::fs::metadata(f).ok()).map_or(0, |m| m.len());
    let status = loop {
        tokio::select! {
            () = job.stop.cancelled() => {
                let _ = child.kill().await;
                return Err(Error::cancelled());
            }
            line = lines.next_line(), if open => match line {
                Ok(Some(l)) => {
                    let low = l.to_lowercase();
                    let matters = ["error", "fatal", "warning", "hint", "detail", "denied", "failed", "refuse", "mismatch", "abort"].iter().any(|w| low.contains(w));
                    if matters && kept.len() < 200 {
                        kept.push(l.clone());
                    }
                    last = l;
                }
                _ => open = false,
            },
            _ = tick.tick() => job.report(size(), None, &last),
            s = child.wait(), if !open => break s?,
        }
    };
    job.report(size(), None, "");
    if status.success() {
        return Ok(kept);
    }
    let text = if kept.is_empty() { last } else { kept.join("\n") };
    let low = text.to_lowercase();
    let kind = match () {
        () if low.contains("password authentication failed") || low.contains("access denied for user") => Kind::Auth,
        () if low.contains("permission denied") || low.contains("access denied") => Kind::Permission,
        () => Kind::Database,
    };
    Err(Error::new(kind, format!("{} reported a problem.", tool.name)).detail(text))
}

// ---- backup ----

/// `t` is the database to back up, and `server` the version that `info` returned.
pub async fn backup(job: &Job, e: Engine, t: &Target, server: &str, o: &BackupOptions, path: &Path) -> Result<BackupDone> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    // The file gets its name only when it is complete. It stays readable by its owner only.
    let tmp = tempfile::Builder::new().prefix(".bakudb-").suffix(".partial").tempfile_in(dir)?;
    let mut done = match e {
        Engine::Postgres => pg_dump(job, t, major(server), o, tmp.path()).await?,
        Engine::Mysql | Engine::Mariadb => mysql_dump(job, t, e, o, tmp.path()).await?,
        Engine::Sqlite if o.format == "sql" => sqlite_script(job, t, o, tmp.path()).await?,
        Engine::Sqlite => {
            let source = expand_home(&t.profile.file);
            sqlite_copy(job, &source, tmp.path()).await?;
            BackupDone { tool: "SQLite online backup".into(), ..Default::default() }
        }
        Engine::Redis | Engine::Mongodb => return Err(Error::unsupported(format!("BakuDB has no backups for {}.", e.label()))),
    };
    // Windows only flushes a file through a handle that may write.
    std::fs::OpenOptions::new().write(true).open(tmp.path())?.sync_all()?;
    done.bytes = std::fs::metadata(tmp.path())?.len();
    tmp.persist(path).map_err(|e| Error::from(e.error))?;
    Ok(done)
}

/// Copies a database while others use it.
async fn sqlite_copy(job: &Job, from: &Path, to: &Path) -> Result<()> {
    use rusqlite::backup::{Backup, StepResult};
    let (job, from, to) = (job.clone(), from.to_path_buf(), to.to_path_buf());
    tokio::task::spawn_blocking(move || {
        let e = crate::sqlite::error;
        let src = open_plain(&from, true, false)?;
        let mut dst = open_plain(&to, false, true)?;
        let b = Backup::new(&src, &mut dst).map_err(e)?;
        let mut waited = 0;
        loop {
            job.check()?;
            match b.step(1000).map_err(e)? {
                StepResult::Done => break,
                StepResult::More => waited = 0,
                _ => {
                    waited += 1;
                    if waited > 100 {
                        return Err(Error::new(Kind::Locked, "The database stayed locked by another program."));
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            let p = b.progress();
            job.report((p.pagecount - p.remaining) as u64, Some(p.pagecount as u64), "pages");
        }
        drop(b);
        dst.close().map_err(|(_, x)| e(x))
    })
    .await?
}

async fn sqlite_script(job: &Job, t: &Target, o: &BackupOptions, file: &Path) -> Result<BackupDone> {
    let e = Engine::Sqlite;
    let a = for_engine(e)?;
    let mut s = a.connect(t).await?;
    let s = &mut *s;
    let mut done = BackupDone { tool: "BakuDB".into(), ..Default::default() };
    // One consistent state for all tables
    s.exec("BEGIN", &[]).await?;
    let tables = a.tables(s, "main", None).await?;
    let wanted = |n: &str| o.tables.is_empty() || o.tables.iter().any(|x| x.1 == n);
    let mut out = std::io::BufWriter::new(std::fs::OpenOptions::new().write(true).open(file)?);
    write!(out, "-- SQLite script written by BakuDB\nPRAGMA foreign_keys=OFF;\nBEGIN;\n")?;
    let mut later = Vec::new();
    for t in tables.iter().filter(|t| wanted(&t.name)) {
        job.check()?;
        let mut all = ddl::create_statements(e, t, true)?.into_iter();
        if o.content != Content::DataOnly {
            if t.kind == "view" {
                later.extend(all.by_ref());
            } else if let Some(create) = all.next() {
                writeln!(out, "{create};")?;
            }
        }
        // Indexes and triggers follow after the rows.
        later.extend(all);
        if t.kind == "virtualTable" {
            done.notes.push(format!("The rows of the virtual table “{}” are not part of the script.", t.name));
        }
        if o.content == Content::SchemaOnly || t.kind != "table" {
            continue;
        }
        let cols: Vec<String> = t.columns.iter().filter(|c| c.generated.is_none()).map(|c| c.name.clone()).collect();
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        // `quote` writes a literal with the storage class of the value, which the column type does not tell.
        let quoted: Vec<String> = cols.iter().map(|c| format!("quote({})", ident(e, c))).collect();
        let sql = format!("SELECT {} FROM {}", quoted.join(", "), qualified(e, "main", &t.name));
        let head = format!("INSERT INTO {} ({}) VALUES (", ident(e, &t.name), list(e, &cols));
        let read = job.guard(s.canceller(), s.stream(&sql, &[], tx));
        let write = async {
            while let Some(c) = rx.recv().await {
                let Chunk::Rows(rows) = c else { continue };
                for r in &rows {
                    let v: Vec<&str> = r.iter().map(|c| c.text().unwrap_or("NULL")).collect();
                    writeln!(out, "{head}{});", v.join(", "))?;
                }
            }
            Ok::<_, Error>(())
        };
        let (r, w) = tokio::join!(read, write);
        w?;
        r?;
    }
    if o.content != Content::DataOnly {
        for x in later {
            writeln!(out, "{x};")?;
        }
    }
    writeln!(out, "COMMIT;")?;
    out.flush()?;
    let _ = s.exec("ROLLBACK", &[]).await;
    Ok(done)
}

// ---- looking into a file ----

pub async fn inspect(path: &Path, tool_dir: Option<&str>) -> Result<Inspection> {
    const SHOWN: usize = 500;
    let mut head = [0u8; 16];
    let mut f = std::fs::File::open(path).map_err(|e| Error::new(Kind::Io, format!("{}: {e}", path.display())))?;
    let n = f.read(&mut head)?;
    let mut out = Inspection { bytes: f.metadata()?.len(), ..Default::default() };
    if head[..n].starts_with(b"SQLite format 3\0") {
        out.format = "sqlite".into();
        out.engine = Some(Engine::Sqlite);
        let p = path.to_path_buf();
        out.entries = tokio::task::spawn_blocking(move || {
            let e = crate::sqlite::error;
            let c = open_plain(&p, true, false)?;
            let ok: String = c.query_row("PRAGMA quick_check(1)", [], |r| r.get(0)).map_err(e)?;
            if ok != "ok" {
                return Err(Error::new(Kind::Database, format!("The backup is damaged: {ok}")));
            }
            let mut st = c
                .prepare("SELECT type || ' ' || name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type DESC, name")
                .map_err(e)?;
            st.query_map([], |r| r.get(0)).and_then(Iterator::collect::<Result<Vec<String>, _>>).map_err(e)
        })
        .await??;
    } else if head[..n].starts_with(b"PGDMP") {
        out.format = "custom".into();
        out.engine = Some(Engine::Postgres);
        let tool = pg_tool("pg_restore", tool_dir, 0).await?;
        // Only the newest one is sure to understand the archive.
        let tool = tools(&["pg_restore"], tool_dir).await.into_iter().next().unwrap_or(tool);
        let mut c = command(&tool.path);
        c.arg("--list").arg(path).stdout(Stdio::piped());
        let r = c.output().await?;
        if !r.status.success() {
            return Err(Error::new(Kind::Database, "pg_restore could not read this archive.")
                .detail(String::from_utf8_lossy(&r.stderr).trim().to_string()));
        }
        for l in String::from_utf8_lossy(&r.stdout).lines() {
            match l.strip_prefix(';') {
                Some(c) => {
                    let c = c.trim();
                    if ["Archive created", "dbname", "Dumped from", "Dumped by", "TOC Entries"].iter().any(|k| c.starts_with(k)) {
                        out.about.push(c.into());
                    }
                }
                // `3363; 1259 16385 TABLE public t owner`
                None => out.entries.push(l.splitn(4, ' ').nth(3).unwrap_or(l).to_string()),
            }
        }
    } else {
        out.format = "sql".into();
        let p = path.to_path_buf();
        out = tokio::task::spawn_blocking(move || {
            let text = script::open_text(&p, "")?;
            let lines = std::io::BufRead::lines(std::io::BufReader::new(text.take(256 * 1024)));
            for l in lines {
                // The last line may be cut in the middle of a character.
                let Ok(l) = l else { break };
                let t = l.trim();
                if t.starts_with("-- Dumped")
                    || t.starts_with("-- MySQL dump")
                    || t.starts_with("-- MariaDB dump")
                    || t.starts_with("-- Host:")
                    || t.starts_with("-- Server version")
                {
                    out.about.push(t.trim_start_matches("--").trim().into());
                }
                out.engine = out.engine.or(match t {
                    t if t.contains("PostgreSQL database dump") => Some(Engine::Postgres),
                    t if t.contains("MariaDB dump") => Some(Engine::Mariadb),
                    t if t.contains("MySQL dump") => Some(Engine::Mysql),
                    t if t.contains("PRAGMA foreign_keys") => Some(Engine::Sqlite),
                    _ => None,
                });
                let u = t.to_ascii_uppercase();
                if ["CREATE ", "ALTER ", "DROP ", "INSERT ", "COPY ", "DELETE ", "UPDATE ", "TRUNCATE "].iter().any(|w| u.starts_with(w)) {
                    out.entries.push(t.chars().take(120).collect());
                }
            }
            Ok::<_, Error>(out)
        })
        .await??;
        out.more = out.bytes > 256 * 1024;
    }
    if out.entries.len() > SHOWN {
        out.entries.truncate(SHOWN);
        out.more = true;
    }
    Ok(out)
}

// ---- restore ----

/// Restores into the database of `t`. The interface asks for the name of the destination first.
pub async fn restore(job: &Job, e: Engine, t: &Target, server: &str, format: &str, path: &Path, o: &RestoreOptions) -> Result<Restored> {
    if t.profile.read_only {
        return Err(Error::read_only());
    }
    match format {
        "custom" if e == Engine::Postgres => {
            let tool = pg_tool("pg_restore", o.tool_dir.as_deref(), major(server)).await?;
            let mut done = Restored::default();
            let mut c = command(&tool.path);
            let _secret = pg_environment(&mut c, t, &tool, &mut done.notes)?;
            c.arg("--no-password").arg("--verbose").arg(format!("--dbname={}", pg_dbname(&t.profile.database)));
            match o.content {
                Content::Full => {}
                Content::SchemaOnly => drop(c.arg("--schema-only")),
                Content::DataOnly => drop(c.arg("--data-only")),
            }
            for (on, arg) in [
                (o.clean, "--clean"),
                (o.clean, "--if-exists"),
                (o.no_owner, "--no-owner"),
                (o.no_privileges, "--no-privileges"),
                (o.single_transaction, "--single-transaction"),
                (o.stop_on_error && !o.single_transaction, "--exit-on-error"),
            ] {
                if on {
                    c.arg(arg);
                }
            }
            c.arg(path);
            match run(job, c, &tool, None).await {
                Ok(warnings) => done.notes.extend(warnings),
                Err(x) if x.detail.is_some() && x.kind != Kind::Auth => {
                    done.errors = x.detail.unwrap_or_default().lines().map(Into::into).collect();
                    done.partial = !o.single_transaction;
                }
                Err(x) => return Err(x),
            }
            Ok(done)
        }
        "sql" => {
            let mut s = for_engine(e)?.connect(t).await?;
            let so =
                ScriptOptions { encoding: o.encoding.clone(), single_transaction: o.single_transaction, stop_on_error: o.stop_on_error };
            let r = script::run_file(job, e, &mut *s, path, &so).await?;
            Ok(Restored {
                statements: Some(r.statements),
                errors: r.errors.into_iter().map(|(sql, e)| format!("{}\n    {}", e.message, sql.lines().next().unwrap_or(""))).collect(),
                partial: r.partial,
                notes: vec![],
            })
        }
        "sqlite" if e == Engine::Sqlite => {
            let target = expand_home(&t.profile.file);
            if std::fs::canonicalize(path).ok() == std::fs::canonicalize(&target).ok() {
                return Err(Error::invalid("The backup and the destination are the same file."));
            }
            inspect(path, None).await?;
            sqlite_copy(job, path, &target).await?;
            Ok(Restored::default())
        }
        _ => Err(Error::unsupported(format!("This backup cannot be restored into {}.", e.label()))),
    }
}

/// libpq reads a name with `=` or a URL prefix as connection settings, so it is written as one setting.
fn pg_dbname(name: &str) -> String {
    format!("dbname='{}'", name.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// Whether the destination already contains something
pub async fn occupied(e: Engine, s: &mut dyn Session, schema: Option<&str>) -> Result<usize> {
    let a = for_engine(e)?;
    let mut n = 0;
    for x in a.schemas(s).await?.into_iter().filter(|x| !x.system && schema.is_none_or(|w| w == x.name)) {
        n += a.objects(s, &x.name, ObjectKind::Table).await?.len();
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_versions() {
        assert_eq!(major("pg_dump (PostgreSQL) 18.7 (Homebrew)"), 18);
        assert_eq!(major("mysqldump  Ver 8.4.6 for macos14 on arm64 (MySQL Community Server - GPL)"), 8);
        assert_eq!(major("mysqldump  Ver 10.19 Distrib 10.11.6-MariaDB, for debian-linux-gnu"), 10);
        assert_eq!(major("pg_dump (PostgreSQL) 19beta1"), 19);
        assert_eq!(major("17.5 (Debian 17.5-1.pgdg120+1)"), 17);
    }
}
