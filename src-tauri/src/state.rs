//! Everything the commands share.

use crate::{
    logging,
    secrets::{SecretKind, SecretStore},
    settings::Settings,
    store::Store,
};
use async_trait::async_trait;
use bakudb_core::{
    adapter::Cancel,
    config::{Profile, Secret},
    error::{Error, Kind, Result},
    job::Job,
    manager::{Db, Lease, Manager, Open, Secrets},
    mongo::MongoDb,
    redis_db::RedisDb,
    ssh::KnownHosts,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickRequest {
    pub title: String,
    /// `open`, `save` or `folder`
    pub mode: String,
    #[serde(default)]
    pub name: String,
    /// Label and extensions
    #[serde(default)]
    pub filters: Vec<(String, Vec<String>)>,
}

/// What needs a desktop. Tests replace it.
#[async_trait]
pub trait Desktop: Send + Sync {
    async fn pick(&self, r: PickRequest) -> Option<PathBuf>;
    fn copy(&self, text: String) -> Result<()>;
    fn emit(&self, event: &str, payload: Value);
}

pub struct App {
    pub store: Store,
    pub settings: RwLock<Settings>,
    pub secrets: Arc<dyn SecretStore>,
    pub desktop: Arc<dyn Desktop>,
    pub sql: Manager,
    pub redis: Mutex<HashMap<String, Arc<RedisDb>>>,
    pub mongo: Mutex<HashMap<String, Arc<MongoDb>>>,
    /// Profiles of open connections, including those that were never saved
    pub open: Mutex<HashMap<String, Profile>>,
    jobs: Mutex<HashMap<String, CancellationToken>>,
    /// Files the user picked in this session. Commands accept no others.
    granted: Mutex<HashSet<PathBuf>>,
    pub data_dir: PathBuf,
}

pub type St<'a> = tauri::State<'a, Arc<App>>;

/// A browsing connection together with what it belongs to
pub struct Use {
    pub open: Arc<Open>,
    pub db: Arc<Db>,
    lease: Lease,
}
impl Deref for Use {
    type Target = Lease;
    fn deref(&self) -> &Lease {
        &self.lease
    }
}
impl DerefMut for Use {
    fn deref_mut(&mut self) -> &mut Lease {
        &mut self.lease
    }
}
impl Use {
    /// For transactions: the connection is only reused after `finish`.
    pub fn exclusive(self) -> Self {
        Self { lease: self.lease.exclusive(), ..self }
    }
    pub fn finish(self) {
        self.lease.finish();
    }
    pub fn writable(&self) -> Result<()> {
        if self.open.profile.read_only { Err(Error::read_only()) } else { Ok(()) }
    }
}

/// Runs in the list of jobs until it is dropped.
pub struct Running {
    app: Arc<App>,
    id: String,
    pub job: Job,
}
impl Drop for Running {
    fn drop(&mut self) {
        self.app.jobs.lock().unwrap().remove(&self.id);
    }
}

impl App {
    pub fn new(data_dir: &Path, secrets: Arc<dyn SecretStore>, desktop: Arc<dyn Desktop>) -> Result<Arc<Self>> {
        std::fs::create_dir_all(data_dir)?;
        let store = Store::open(&data_dir.join("bakudb.sqlite"))?;
        let settings = store.get::<Settings>("settings")?.unwrap_or_default().check();
        logging::init(&data_dir.join("logs"), &settings.log_level);
        store.trim(settings.history_days, settings.history_max, settings.monitor_history_days)?;
        let user_file = std::env::home_dir().map(|h| h.join(".ssh").join("known_hosts"));
        Ok(Arc::new(Self {
            store,
            settings: RwLock::new(settings),
            secrets,
            desktop,
            sql: Manager::new(KnownHosts { app_file: data_dir.join("known_hosts"), user_file }),
            redis: Mutex::default(),
            mongo: Mutex::default(),
            open: Mutex::default(),
            jobs: Mutex::default(),
            granted: Mutex::default(),
            data_dir: data_dir.into(),
        }))
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    // ---- connections ----

    /// Saved credentials of a profile. The credential store may block, or ask the user.
    pub async fn saved_secrets(&self, id: &str) -> Result<Secrets> {
        let Ok(p) = self.store.profile(id) else { return Ok(Secrets::default()) };
        let (store, id) = (self.secrets.clone(), id.to_string());
        tokio::task::spawn_blocking(move || {
            let get = |on: bool, k| if on { store.get(&id, k) } else { Ok(None) };
            Ok(Secrets { password: get(p.has_password, SecretKind::Password)?, ssh: get(p.has_ssh_secret, SecretKind::Ssh)? })
        })
        .await?
    }

    /// `None` leaves a credential as it is, an empty text deletes it.
    pub async fn save_secret(&self, id: &str, kind: SecretKind, value: Option<Secret>) -> Result<()> {
        let Some(v) = value else { return Ok(()) };
        let keep = !v.is_empty();
        let (store, id2) = (self.secrets.clone(), id.to_string());
        tokio::task::spawn_blocking(move || if keep { store.set(&id2, kind, &v) } else { store.delete(&id2, kind) }).await??;
        match kind {
            SecretKind::Password => self.store.set_secrets(id, Some(keep), None),
            SecretKind::Ssh => self.store.set_secrets(id, None, Some(keep)),
        }
    }

    pub fn redis(&self, id: &str) -> Result<Arc<RedisDb>> {
        self.redis.lock().unwrap().get(id).cloned().ok_or_else(closed)
    }
    pub fn mongo(&self, id: &str) -> Result<Arc<MongoDb>> {
        self.mongo.lock().unwrap().get(id).cloned().ok_or_else(closed)
    }

    pub async fn using(&self, id: &str, database: &str) -> Result<Use> {
        let open = self.sql.get(id)?;
        let db = open.db(database);
        let lease = db.lease().await?;
        Ok(Use { open, db, lease })
    }

    /// Waits for a statement, stops it after the time limit of the profile, and lets the interface cancel it.
    pub async fn limited<T>(
        &self,
        op: Option<&str>,
        secs: u64,
        cancel: Arc<dyn Cancel>,
        work: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        let _tracked = op.map(|o| self.sql.track(o, cancel.clone()));
        tokio::pin!(work);
        let mut late = false;
        loop {
            tokio::select! {
                r = &mut work => return match r {
                    Err(e) if late && e.kind == Kind::Cancelled => Err(Error::new(Kind::Timeout, format!("This was stopped after the time limit of {secs} seconds."))),
                    r => r,
                },
                () = tokio::time::sleep(Duration::from_secs(secs)), if secs > 0 && !late => {
                    late = true;
                    let _ = cancel.cancel().await;
                }
            }
        }
    }

    pub async fn close(&self, id: &str) {
        self.sql.disconnect(id).await;
        self.redis.lock().unwrap().remove(id);
        self.mongo.lock().unwrap().remove(id);
        self.open.lock().unwrap().remove(id);
    }

    pub async fn shutdown(&self) {
        for j in self.jobs.lock().unwrap().values() {
            j.cancel();
        }
        self.sql.shutdown().await;
    }

    // ---- jobs ----

    pub fn job(self: &Arc<Self>, id: &str) -> Running {
        let (desktop, name) = (self.desktop.clone(), id.to_string());
        let begun = Instant::now();
        let last = AtomicU64::new(0);
        let job = Job::new(move |done, total, text| {
            // The interface does not need more than ten updates a second.
            let now = begun.elapsed().as_millis() as u64 / 100 + 1;
            if last.swap(now, Ordering::Relaxed) != now {
                desktop.emit("job", json!({ "job": name, "done": done, "total": total, "text": text }));
            }
        });
        self.jobs.lock().unwrap().insert(id.into(), job.stop.clone());
        Running { app: self.clone(), id: id.into(), job }
    }
    pub fn stop_job(&self, id: &str) {
        if let Some(j) = self.jobs.lock().unwrap().get(id) {
            j.cancel();
        }
    }

    // ---- files ----

    pub fn grant(&self, p: PathBuf) -> String {
        let s = p.to_string_lossy().into_owned();
        self.granted.lock().unwrap().insert(p);
        s
    }
    /// The interface names files only by paths that a dialog returned.
    pub fn granted(&self, path: &str) -> Result<PathBuf> {
        let p = PathBuf::from(path);
        if self.granted.lock().unwrap().contains(&p) {
            Ok(p)
        } else {
            Err(Error::new(Kind::Permission, "Choose this file again in the file dialog."))
        }
    }
}

fn closed() -> Error {
    Error::new(Kind::ConnectionLost, "This connection is not open.")
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: &'static str,
    pub os: &'static str,
    pub data_dir: String,
}
