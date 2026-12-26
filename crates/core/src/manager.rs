//! Open connections. Browsing uses a small pool. Every editor tab has a session of its own, so its
//! transactions, settings and temporary tables stay together.

use crate::{
    adapter::*,
    config::{Profile, Secret},
    error::{Error, Kind, Result},
    model::*,
    sql::{self, Class, split::ParamValue},
    ssh::{self, KnownHosts},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    ops::{Deref, DerefMut},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Longest wait for a free connection of the pool
const POOL_WAIT: Duration = Duration::from_secs(20);
/// A session that was idle for longer is checked before it is used again.
const TRUST_IDLE: Duration = Duration::from_secs(30);

#[derive(Clone, Default)]
pub struct Secrets {
    pub password: Option<Secret>,
    /// SSH password or key passphrase
    pub ssh: Option<Secret>,
}

struct Pool {
    idle: Mutex<Vec<(Instant, Box<dyn Session>)>>,
    slots: Arc<Semaphore>,
}

/// A session borrowed from the pool
pub struct Lease {
    session: Option<Box<dyn Session>>,
    pool: Weak<Pool>,
    /// Sessions that were given up in the middle of a transaction are closed instead of reused.
    reusable: bool,
    _slot: OwnedSemaphorePermit,
}
impl Deref for Lease {
    type Target = dyn Session;
    fn deref(&self) -> &Self::Target {
        &**self.session.as_ref().expect("present until dropped")
    }
}
impl DerefMut for Lease {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut **self.session.as_mut().expect("present until dropped")
    }
}
impl Lease {
    /// Until `finish`, dropping the lease closes the session.
    pub fn exclusive(mut self) -> Self {
        self.reusable = false;
        self
    }
    pub fn finish(mut self) {
        self.reusable = true;
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let (Some(s), Some(pool), true) = (self.session.take(), self.pool.upgrade(), self.reusable)
            && !s.is_closed()
        {
            pool.idle.lock().unwrap().push((Instant::now(), s));
        }
    }
}

/// One database of a server
pub struct Db {
    pub engine: Engine,
    pub adapter: Arc<dyn Adapter>,
    pool: Arc<Pool>,
    open: Weak<Open>,
    name: String,
}

impl Db {
    pub async fn lease(&self) -> Result<Lease> {
        let slot = tokio::time::timeout(POOL_WAIT, self.pool.slots.clone().acquire_owned())
            .await
            .map_err(|_| {
                Error::new(Kind::Exhausted, "All connections of this profile are busy.")
                    .hint("Cancel something, or raise the connection limit of the profile.")
            })?
            .map_err(|_| Error::new(Kind::ConnectionLost, "This connection was closed."))?;
        let mut session = None;
        loop {
            let Some((since, mut s)) = self.pool.idle.lock().unwrap().pop() else { break };
            if s.is_closed() {
                continue;
            }
            if since.elapsed() < TRUST_IDLE
                || matches!(tokio::time::timeout(Duration::from_secs(5), s.tx_state()).await, Ok(Ok(TxState::None)))
            {
                session = Some(s);
                break;
            }
        }
        let session = match session {
            Some(s) => s,
            None => self.connect().await?,
        };
        Ok(Lease { session: Some(session), pool: Arc::downgrade(&self.pool), reusable: true, _slot: slot })
    }

    async fn connect(&self) -> Result<Box<dyn Session>> {
        let open = self.open.upgrade().ok_or_else(|| Error::new(Kind::ConnectionLost, "This connection was closed."))?;
        let mut t = open.target().await?;
        if self.engine == Engine::Postgres {
            t.profile.database = self.name.clone();
        }
        self.adapter.connect(&t).await
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TxInfo {
    pub state: TxState,
    /// Unix time in milliseconds
    pub since: Option<u64>,
}

struct Tab {
    session: tokio::sync::Mutex<TabSession>,
    cancel: Mutex<Option<Arc<dyn Cancel>>>,
    cancelled: AtomicBool,
    _slot: OwnedSemaphorePermit,
}
struct TabSession {
    session: Option<Box<dyn Session>>,
    database: String,
    schema: Option<String>,
    tx: TxInfo,
}

pub struct Open {
    pub profile: Profile,
    pub info: ServerInfo,
    adapter: Arc<dyn Adapter>,
    secrets: Secrets,
    known: KnownHosts,
    tunnel: tokio::sync::Mutex<Option<Arc<ssh::Tunnel>>>,
    dbs: Mutex<HashMap<String, Arc<Db>>>,
    tabs: Mutex<HashMap<String, Arc<Tab>>>,
    tab_slots: Arc<Semaphore>,
    closed: AtomicBool,
}

/// Opens the tunnel of a profile, if it has one.
pub async fn tunnel(p: &Profile, secrets: &Secrets, known: &KnownHosts) -> Result<Option<Arc<ssh::Tunnel>>> {
    let Some(c) = &p.ssh else { return Ok(None) };
    let limit = Duration::from_secs(p.connect_timeout_secs);
    Ok(Some(Arc::new(ssh::open(c, secrets.ssh.as_ref(), known, (&p.host, p.port), limit).await?)))
}

impl Open {
    async fn connect(profile: Profile, secrets: Secrets, known: KnownHosts) -> Result<Arc<Self>> {
        let adapter = for_engine(profile.engine)?;
        let tunnel = tunnel(&profile, &secrets, &known).await?;
        let target = Target { profile: profile.clone(), password: secrets.password.clone(), tunnel: tunnel.clone() };
        let mut session = adapter.connect(&target).await?;
        let info = adapter.info(&mut *session).await?;
        // MySQL profiles also reach MariaDB, whose system tables differ.
        let adapter = for_engine(info.engine)?;
        let limit = profile.max_connections;
        let open = Arc::new(Self {
            adapter,
            secrets,
            known,
            tunnel: tokio::sync::Mutex::new(tunnel),
            dbs: Mutex::default(),
            tabs: Mutex::default(),
            tab_slots: Arc::new(Semaphore::new(limit)),
            closed: AtomicBool::new(false),
            info,
            profile,
        });
        open.db("").pool.idle.lock().unwrap().push((Instant::now(), session));
        Ok(open)
    }

    /// Reopens a tunnel that broke, for example after the computer slept.
    pub async fn target(&self) -> Result<Target> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(Error::new(Kind::ConnectionLost, "This connection was closed."));
        }
        let mut t = self.tunnel.lock().await;
        if t.as_ref().is_some_and(|t| !t.is_alive()) {
            *t = tunnel(&self.profile, &self.secrets, &self.known).await?;
        }
        Ok(Target { profile: self.profile.clone(), password: self.secrets.password.clone(), tunnel: t.clone() })
    }

    pub fn tunnel_alive(&self) -> Option<bool> {
        self.tunnel.try_lock().ok()?.as_ref().map(|t| t.is_alive())
    }

    /// An empty name means the database of the profile.
    pub fn db(self: &Arc<Self>, name: &str) -> Arc<Db> {
        let name = if name.is_empty() || self.profile.engine != Engine::Postgres {
            self.info.database.clone().unwrap_or_default()
        } else {
            name.to_string()
        };
        self.dbs
            .lock()
            .unwrap()
            .entry(name.clone())
            .or_insert_with(|| {
                Arc::new(Db {
                    engine: self.info.engine,
                    adapter: self.adapter.clone(),
                    pool: Arc::new(Pool { idle: Mutex::default(), slots: Arc::new(Semaphore::new(self.profile.max_connections)) }),
                    open: Arc::downgrade(self),
                    name,
                })
            })
            .clone()
    }

    fn tab(&self, id: &str) -> Result<Arc<Tab>> {
        let mut tabs = self.tabs.lock().unwrap();
        if let Some(t) = tabs.get(id) {
            return Ok(t.clone());
        }
        let slot = self.tab_slots.clone().try_acquire_owned().map_err(|_| {
            Error::new(
                Kind::Exhausted,
                format!("{} editor tabs already hold a connection, which is the limit of this profile.", self.profile.max_connections),
            )
            .hint("Close a tab, or raise the connection limit of the profile.")
        })?;
        let t = Arc::new(Tab {
            session: tokio::sync::Mutex::new(TabSession {
                session: None,
                database: String::new(),
                schema: None,
                tx: TxInfo { state: TxState::None, since: None },
            }),
            cancel: Mutex::default(),
            cancelled: AtomicBool::new(false),
            _slot: slot,
        });
        tabs.insert(id.into(), t.clone());
        Ok(t)
    }

    pub async fn cancel_tab(&self, id: &str) -> Result<()> {
        let tab = self.tabs.lock().unwrap().get(id).cloned();
        let Some(tab) = tab else { return Ok(()) };
        tab.cancelled.store(true, Ordering::SeqCst);
        let c = tab.cancel.lock().unwrap().clone();
        match c {
            Some(c) => c.cancel().await,
            None => Ok(()),
        }
    }

    /// The server rolls back what was not committed.
    pub fn close_tab(&self, id: &str) {
        self.tabs.lock().unwrap().remove(id);
    }

    pub fn open_transactions(&self) -> usize {
        self.tabs.lock().unwrap().values().filter(|t| t.session.try_lock().map_or(true, |s| s.tx.state != TxState::None)).count()
    }

    pub async fn run(self: &Arc<Self>, r: RunRequest) -> Result<ScriptResult> {
        let engine = self.info.engine;
        let statements = sql::split(engine, &r.sql);
        if statements.is_empty() {
            return Err(Error::invalid("There is no statement to run."));
        }
        let tab = self.tab(&r.tab)?;
        let mut guard = tab.session.try_lock().map_err(|_| Error::new(Kind::Invalid, "This tab is still running a statement."))?;
        tab.cancelled.store(false, Ordering::SeqCst);
        let ts = &mut *guard;
        let mut started_new = false;
        if ts.session.as_ref().is_some_and(|s| s.is_closed()) || (ts.session.is_some() && ts.database != r.database) {
            ts.session = None;
            started_new = true;
        }
        if ts.session.is_none() {
            let s = self.db(&r.database).connect().await?;
            *tab.cancel.lock().unwrap() = Some(s.canceller());
            *ts = TabSession {
                session: Some(s),
                database: r.database.clone(),
                schema: None,
                tx: TxInfo { state: TxState::None, since: None },
            };
        }
        let session = ts.session.as_mut().expect("just opened");
        if let Some(schema) = r.schema.as_ref().filter(|s| !s.is_empty() && ts.schema.as_ref() != Some(*s)) {
            let q = sql::ident(engine, schema);
            match engine {
                Engine::Postgres => drop(session.exec(&format!("SET search_path TO {q}, public"), &[]).await?),
                e if e.is_mysql() => drop(session.run(&format!("USE {q}"), 0).await?),
                _ => {}
            }
            ts.schema = Some(schema.clone());
        }
        let limit = r.limit.clamp(1, 100_000);
        let mut out = ScriptResult { results: vec![], tx: ts.tx, new_session: started_new, skipped: 0 };
        let total = statements.len();
        let begun = Instant::now();
        for (n, st) in statements.into_iter().enumerate() {
            let start = Instant::now();
            let result = self.one(&tab, session, &mut ts.tx, &st, &r, limit).await;
            let failed = result.is_err();
            let lost = result.as_ref().is_err_and(|e| e.kind == Kind::ConnectionLost);
            // Thousands of INSERT statements must not fill the interface.
            if n < 200 || failed || n + 1 == total {
                let (output, error) = match result {
                    Ok(o) => (Some(o), None),
                    Err(e) => (None, Some(e)),
                };
                out.results.push(StatementResult {
                    index: n,
                    text: st.text.chars().take(2000).collect(),
                    start: st.start,
                    end: st.end,
                    verb: st.verb,
                    class: st.class,
                    duration_ms: start.elapsed().as_secs_f64() * 1000.0,
                    output,
                    error,
                });
            } else {
                out.skipped += 1;
            }
            if failed && (r.stop_on_error || lost || tab.cancelled.load(Ordering::SeqCst)) {
                break;
            }
        }
        // The server knows best, for example after a statement that commits by itself.
        ts.tx = match session.is_closed() {
            true => TxInfo { state: TxState::None, since: None },
            false => match session.tx_state().await {
                Ok(TxState::None) => TxInfo { state: TxState::None, since: None },
                Ok(state) => TxInfo { state, since: ts.tx.since.or(Some(now_ms() - begun.elapsed().as_millis() as u64)) },
                Err(_) => TxInfo { state: TxState::None, since: None },
            },
        };
        out.tx = ts.tx;
        if session.is_closed() {
            ts.session = None;
            *tab.cancel.lock().unwrap() = None;
        }
        Ok(out)
    }

    async fn one(
        &self,
        tab: &Tab,
        s: &mut Box<dyn Session>,
        tx: &mut TxInfo,
        st: &sql::Statement,
        r: &RunRequest,
        limit: usize,
    ) -> Result<RunOutput> {
        let engine = self.info.engine;
        if st.incomplete {
            return Err(Error::invalid("This statement has a string or comment that is not closed."));
        }
        if self.profile.read_only && sql::split::blocked_when_read_only(st) {
            return Err(Error::read_only());
        }
        if tab.cancelled.load(Ordering::SeqCst) {
            return Err(Error::cancelled());
        }
        let text = if st.params.is_empty() { st.text.clone() } else { sql::bind_params(engine, &st.text, &r.params)? };
        if !r.autocommit && tx.state == TxState::None && st.class != Class::Transaction {
            s.exec("BEGIN", &[]).await?;
            *tx = TxInfo { state: TxState::Active, since: Some(now_ms()) };
        }
        let was_open = tx.state != TxState::None;
        let cancel = s.canceller();
        let run = s.run(&text, limit);
        tokio::pin!(run);
        let secs = self.profile.query_timeout_secs;
        let mut timed_out = false;
        let result = loop {
            tokio::select! {
                r = &mut run => break r,
                () = tokio::time::sleep(Duration::from_secs(secs)), if secs > 0 && !timed_out => {
                    timed_out = true;
                    if let Err(e) = cancel.cancel().await {
                        log::warn!("A statement could not be stopped after its time limit: {e}");
                    }
                }
            }
        };
        match result {
            Ok(o) => {
                if st.class == Class::Transaction {
                    match st.verb.as_str() {
                        "BEGIN" | "START" => *tx = TxInfo { state: TxState::Active, since: Some(now_ms()) },
                        "COMMIT" | "END" | "ROLLBACK" | "ABORT" => *tx = TxInfo { state: TxState::None, since: None },
                        _ => {}
                    }
                }
                Ok(o)
            }
            Err(e) if timed_out && e.kind == Kind::Cancelled => {
                Err(Error::new(Kind::Timeout, format!("The statement was stopped after the time limit of {secs} seconds."))
                    .hint("The limit is part of the connection profile."))
            }
            Err(mut e) if e.kind == Kind::ConnectionLost => {
                let what = if matches!(st.verb.as_str(), "COMMIT" | "END") {
                    "It is not known whether the COMMIT took effect. Check the data before you repeat anything."
                } else if was_open {
                    "The open transaction was not committed, so the server rolls it back."
                } else if st.class == Class::Read {
                    "The statement only read data. It can be run again."
                } else {
                    "It is not known whether the statement took effect. Check the data before you repeat it."
                };
                e.hint = Some(what.into());
                Err(e)
            }
            Err(e) => Err(e),
        }
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRequest {
    pub tab: String,
    #[serde(default)]
    pub database: String,
    #[serde(default)]
    pub schema: Option<String>,
    pub sql: String,
    #[serde(default)]
    pub params: HashMap<String, ParamValue>,
    pub limit: usize,
    pub autocommit: bool,
    pub stop_on_error: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatementResult {
    pub index: usize,
    pub text: String,
    pub start: usize,
    pub end: usize,
    pub verb: String,
    pub class: Class,
    pub duration_ms: f64,
    pub output: Option<RunOutput>,
    pub error: Option<Error>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptResult {
    pub results: Vec<StatementResult>,
    pub tx: TxInfo,
    /// The previous session was gone, so its settings and temporary tables are too.
    pub new_session: bool,
    /// Successful statements that are not listed
    pub skipped: usize,
}

/// All SQL connections, by profile
pub struct Manager {
    open: Mutex<HashMap<String, Arc<Open>>>,
    pub known: KnownHosts,
    /// Things that can be cancelled by the name the interface gave them
    running: Arc<Mutex<HashMap<String, Arc<dyn Cancel>>>>,
}

pub struct Running {
    id: String,
    list: Arc<Mutex<HashMap<String, Arc<dyn Cancel>>>>,
}
impl Drop for Running {
    fn drop(&mut self) {
        self.list.lock().unwrap().remove(&self.id);
    }
}

impl Manager {
    pub fn new(known: KnownHosts) -> Self {
        crate::tls::install_provider();
        Self { open: Mutex::default(), known, running: Arc::default() }
    }

    pub async fn connect(&self, p: Profile, secrets: Secrets) -> Result<Arc<Open>> {
        let id = p.id.clone();
        let open = Open::connect(p, secrets, self.known.clone()).await?;
        self.open.lock().unwrap().insert(id, open.clone());
        Ok(open)
    }

    /// Connects, reads the version and disconnects.
    pub async fn test(&self, p: Profile, secrets: Secrets) -> Result<(ServerInfo, f64)> {
        let start = Instant::now();
        let open = Open::connect(p, secrets, self.known.clone()).await?;
        Ok((open.info.clone(), start.elapsed().as_secs_f64() * 1000.0))
    }

    pub fn get(&self, id: &str) -> Result<Arc<Open>> {
        self.open.lock().unwrap().get(id).cloned().ok_or_else(|| Error::new(Kind::ConnectionLost, "This connection is not open."))
    }
    pub fn list(&self) -> Vec<Arc<Open>> {
        self.open.lock().unwrap().values().cloned().collect()
    }

    pub async fn disconnect(&self, id: &str) {
        let Some(o) = self.open.lock().unwrap().remove(id) else { return };
        o.closed.store(true, Ordering::SeqCst);
        let tabs: Vec<_> = o.tabs.lock().unwrap().drain().map(|t| t.1).collect();
        for t in tabs {
            t.cancelled.store(true, Ordering::SeqCst);
            let c = t.cancel.lock().unwrap().clone();
            if let (Some(c), Err(_)) = (c, t.session.try_lock()) {
                let _ = tokio::time::timeout(Duration::from_secs(3), c.cancel()).await;
            }
        }
        for db in o.dbs.lock().unwrap().values() {
            db.pool.slots.close();
            db.pool.idle.lock().unwrap().clear();
        }
    }

    pub async fn shutdown(&self) {
        let ids: Vec<String> = self.open.lock().unwrap().keys().cloned().collect();
        for id in ids {
            self.disconnect(&id).await;
        }
    }

    /// Makes an operation cancellable until the returned value is dropped.
    pub fn track(&self, id: &str, c: Arc<dyn Cancel>) -> Running {
        self.running.lock().unwrap().insert(id.into(), c);
        Running { id: id.into(), list: self.running.clone() }
    }
    pub async fn cancel(&self, id: &str) -> Result<()> {
        let c = self.running.lock().unwrap().get(id).cloned();
        match c {
            Some(c) => c.cancel().await,
            None => Ok(()),
        }
    }
}
