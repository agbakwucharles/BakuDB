//! The Redis workspace. Keys are listed with SCAN, never with KEYS.

use crate::{
    config::{Profile, Secret, TlsMode},
    error::{Error, Kind, Result},
    manager::{Secrets, tunnel},
    model::*,
    ssh::{KnownHosts, Tunnel},
    tls,
};
use redis::{AsyncConnectionConfig, Cmd, ErrorKind, FromRedisValue, RedisConnectionInfo, RedisError, Value, aio::MultiplexedConnection};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::io::{AsyncRead, AsyncWrite};

/// Longest string that is loaded for viewing. Anything longer cannot be edited here.
const MAX_STRING: i64 = 1024 * 1024;

pub fn error(e: RedisError) -> Error {
    let code = e.code().map(str::to_string);
    let text = e.detail().map_or_else(|| e.to_string(), str::to_string);
    let kind = match (e.kind(), code.as_deref()) {
        (ErrorKind::AuthenticationFailed, _) | (_, Some("WRONGPASS" | "NOAUTH")) => Kind::Auth,
        (_, Some("NOPERM")) => Kind::Permission,
        (_, Some("READONLY")) => Kind::ReadOnly,
        _ if e.is_timeout() => Kind::Timeout,
        _ if e.is_connection_dropped() || e.is_io_error() => Kind::ConnectionLost,
        _ => Kind::Database,
    };
    let mut out = Error::new(kind, text);
    match code.as_deref() {
        Some("MOVED" | "ASK") => {
            out.message = "This key is stored on another node of the cluster.".into();
            out.detail = e.detail().map(Into::into);
            out.hint = Some("BakuDB talks to one node at a time. Connect to the node that is named in the details.".into());
        }
        Some("NOAUTH") => out.hint = Some("Enter a password in the connection profile.".into()),
        _ => {}
    }
    out.code = code;
    out
}

/// Text, or hexadecimal digits for names and values that are not UTF-8
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bin {
    pub v: String,
    #[serde(default)]
    pub hex: bool,
}
impl Bin {
    pub fn new(b: Vec<u8>) -> Self {
        match String::from_utf8(b) {
            Ok(v) => Self { v, hex: false },
            Err(e) => Self { v: hex(e.as_bytes()), hex: true },
        }
    }
    pub fn bytes(&self) -> Result<Vec<u8>> {
        if self.hex {
            unhex(&self.v).ok_or_else(|| Error::invalid("Binary values need pairs of hexadecimal digits."))
        } else {
            Ok(self.v.clone().into_bytes())
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyInfo {
    pub key: Bin,
    pub kind: String,
    /// Milliseconds until the key expires. Missing if it does not.
    pub ttl_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Scan {
    pub keys: Vec<KeyInfo>,
    /// Pass it on to continue. `0` means the end.
    pub cursor: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// Hash field, list position, score or stream id
    pub name: Option<Bin>,
    pub value: Bin,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyValue {
    pub key: Bin,
    pub kind: String,
    pub ttl_ms: Option<i64>,
    /// Bytes of a string, or the number of entries
    pub length: i64,
    pub encoding: Option<String>,
    pub memory: Option<i64>,
    /// The string, unless it is too long
    pub text: Option<Bin>,
    pub entries: Vec<Entry>,
    pub next: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "op")]
pub enum Change {
    /// Fails if the key exists and `create` is set. Keeps the time to live otherwise.
    SetString {
        value: Bin,
        create: bool,
    },
    HashSet {
        field: Bin,
        value: Bin,
        create: bool,
    },
    HashDelete {
        field: Bin,
    },
    ListPush {
        value: Bin,
        front: bool,
        create: bool,
    },
    /// `expected` is the value that was on screen, because positions move.
    ListSet {
        index: i64,
        expected: Bin,
        value: Bin,
    },
    ListDelete {
        index: i64,
        expected: Bin,
    },
    SetAdd {
        member: Bin,
        create: bool,
    },
    SetDelete {
        member: Bin,
    },
    SortedAdd {
        member: Bin,
        score: String,
        create: bool,
    },
    SortedDelete {
        member: Bin,
    },
    StreamAdd {
        fields: Vec<(Bin, Bin)>,
        create: bool,
    },
    StreamDelete {
        id: String,
    },
    /// Without a value the key never expires.
    Expire {
        ttl_ms: Option<i64>,
    },
    Rename {
        to: Bin,
    },
    Delete,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisInfo {
    pub version: String,
    pub mode: String,
    pub role: String,
    /// Number of databases, if the server tells
    pub databases: Option<i64>,
    /// Keys per database, only those that have any
    pub keyspace: Vec<(i64, i64)>,
    pub encrypted: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandCheck {
    pub writes: bool,
    /// Why the command needs care
    pub warning: Option<String>,
    pub refused: Option<String>,
}

pub struct RedisDb {
    pub profile: Profile,
    secrets: Secrets,
    known: KnownHosts,
    tunnel: tokio::sync::Mutex<Option<Arc<Tunnel>>>,
    /// One connection per database, because SELECT changes the whole connection
    connections: tokio::sync::Mutex<HashMap<i64, MultiplexedConnection>>,
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

impl RedisDb {
    pub async fn connect(profile: Profile, secrets: Secrets, known: KnownHosts) -> Result<(Self, RedisInfo)> {
        tls::install_provider();
        let t = tunnel(&profile, &secrets, &known).await?;
        let me = Self { profile, secrets, known, tunnel: tokio::sync::Mutex::new(t), connections: Default::default() };
        let info = me.info().await?;
        Ok((me, info))
    }

    pub fn default_db(&self) -> i64 {
        self.profile.database.trim().parse().unwrap_or(0)
    }

    async fn stream(&self) -> Result<Box<dyn Stream>> {
        let p = &self.profile;
        #[cfg(unix)]
        if let Some(path) = &p.socket {
            let s = tokio::net::UnixStream::connect(crate::config::expand_home(path))
                .await
                .map_err(|e| Error::new(Kind::Network, format!("{path}: {e}")))?;
            return Ok(Box::new(s));
        }
        let mut t = self.tunnel.lock().await;
        if t.as_ref().is_some_and(|t| !t.is_alive()) {
            *t = tunnel(p, &self.secrets, &self.known).await?;
        }
        let address = t.as_ref().map_or((p.host.as_str(), p.port), |t| ("127.0.0.1", t.port));
        let s = tokio::net::TcpStream::connect(address)
            .await
            .map_err(|e| Error::new(Kind::Network, format!("Could not reach {}:{}: {e}", p.host, p.port)))?;
        let _ = s.set_nodelay(true);
        // Redis has no way to ask whether TLS is available, so `prefer` means without.
        if matches!(p.tls.mode, TlsMode::Disable | TlsMode::Prefer) {
            return Ok(Box::new(s));
        }
        let config = tls::client_config(&p.tls)?;
        let s = tokio_rustls::TlsConnector::from(Arc::new(config)).connect(tls::server_name(&p.host)?, s).await;
        Ok(Box::new(s.map_err(|e| {
            if e.kind() == std::io::ErrorKind::UnexpectedEof {
                Error::new(Kind::Tls, "The server closed the connection during the TLS handshake. It may not use TLS on this port.")
            } else {
                tls::explain(&e.to_string())
            }
        })?))
    }

    async fn open(&self, db: i64) -> Result<MultiplexedConnection> {
        let work = async {
            let s = self.stream().await?;
            let mut i = RedisConnectionInfo::default().set_db(db).set_lib_name("BakuDB", env!("CARGO_PKG_VERSION"));
            if !self.profile.username.is_empty() {
                i = i.set_username(&self.profile.username);
            }
            if let Some(pw) = &self.secrets.password {
                i = i.set_password(pw.as_str());
            }
            let limit = match self.profile.query_timeout_secs {
                0 => None,
                n => Some(Duration::from_secs(n)),
            };
            let c = AsyncConnectionConfig::new().set_response_timeout(limit);
            let (c, drive) = MultiplexedConnection::new_with_config(&i, s, c).await.map_err(|e| self.failed(e))?;
            tokio::spawn(drive);
            Ok(c)
        };
        tokio::time::timeout(Duration::from_secs(self.profile.connect_timeout_secs), work)
            .await
            .map_err(|_| Error::new(Kind::Timeout, format!("{} did not answer in time.", self.profile.host)))?
    }

    fn failed(&self, e: RedisError) -> Error {
        let e = error(e);
        match (e.kind, self.secrets.password.is_some()) {
            (Kind::Auth, false) => {
                Error::new(Kind::NeedsSecret, "This server needs a password.").data(serde_json::json!({ "secret": "password" }))
            }
            _ => e,
        }
    }

    async fn run<T: FromRedisValue>(&self, db: i64, c: &Cmd) -> Result<T> {
        let mut all = self.connections.lock().await;
        let mut con = match all.get(&db) {
            Some(c) => c.clone(),
            None => {
                let c = self.open(db).await?;
                all.insert(db, c.clone());
                c
            }
        };
        drop(all);
        match c.query_async(&mut con).await {
            Ok(v) => Ok(v),
            Err(e) => {
                let e = self.failed(e);
                if e.kind == Kind::ConnectionLost {
                    // The next command gets a new connection. This one is not repeated, because it may have taken effect.
                    self.connections.lock().await.remove(&db);
                }
                Err(e)
            }
        }
    }

    fn writable(&self) -> Result<()> {
        if self.profile.read_only { Err(Error::read_only()) } else { Ok(()) }
    }

    pub async fn info_text(&self) -> Result<String> {
        self.run(self.default_db(), &cmd(&["INFO"])).await
    }

    pub async fn info(&self) -> Result<RedisInfo> {
        let text = match self.info_text().await {
            // The user may use the data without seeing statistics.
            Err(e) if e.kind == Kind::Permission => String::new(),
            r => r?,
        };
        let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix(':')).map(str::trim).unwrap_or("").to_string();
        let mode = get("redis_mode");
        let mut notes = Vec::new();
        if text.is_empty() {
            notes.push("Your user may not read the server information.".to_string());
        }
        if mode == "cluster" {
            notes.push("This is a node of a cluster. BakuDB shows only the keys of this node.".into());
        }
        if mode == "sentinel" {
            notes.push("This is a Sentinel, which holds no data. Connect to the Redis server it watches.".into());
        }
        if get("role") == "slave" {
            notes.push("This is a replica. It normally refuses changes.".into());
        }
        let databases = match self.run::<Vec<String>>(self.default_db(), &cmd(&["CONFIG", "GET", "databases"])).await {
            Ok(v) => v.get(1).and_then(|n| n.parse().ok()),
            Err(_) => None,
        };
        let keyspace = text
            .lines()
            .filter_map(|l| {
                let (db, rest) = l.strip_prefix("db")?.split_once(":keys=")?;
                Some((db.parse().ok()?, rest.split(',').next()?.parse().ok()?))
            })
            .collect();
        Ok(RedisInfo {
            version: get("redis_version"),
            role: get("role"),
            mode,
            databases,
            keyspace,
            encrypted: self.profile.socket.is_none() && !matches!(self.profile.tls.mode, TlsMode::Disable | TlsMode::Prefer),
            notes,
        })
    }

    pub async fn metrics(&self) -> Result<Vec<Metric>> {
        let start = Instant::now();
        self.run::<Value>(self.default_db(), &cmd(&["PING"])).await?;
        let latency = start.elapsed().as_secs_f64() * 1000.0;
        let text = self.info_text().await?;
        let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix(':')).and_then(|v| v.trim().parse::<f64>().ok());
        let ratio = get("keyspace_hits").zip(get("keyspace_misses")).filter(|(h, m)| h + m > 0.0).map(|(h, m)| h / (h + m) * 100.0);
        let keys = text.lines().filter_map(|l| l.strip_prefix("db")?.split_once(":keys=")?.1.split(',').next()?.parse::<f64>().ok()).sum();
        Ok(vec![
            Metric::new("latency", "Round trip", "ms", Some(latency)),
            Metric::new("clients", "Connected clients", "count", get("connected_clients")),
            Metric::new("memory", "Memory used", "bytes", get("used_memory")),
            Metric::new("keys", "Keys", "count", Some(keys)),
            Metric::new("commands", "Commands", "total", get("total_commands_processed")),
            match ratio {
                Some(r) => Metric::new("hits", "Found keys", "percent", Some(r)),
                None => Metric::missing("hits", "Found keys", "percent", "No key was looked up since the server started."),
            },
            Metric::new("evicted", "Evicted keys", "total", get("evicted_keys")),
            Metric::new("expired", "Expired keys", "total", get("expired_keys")),
        ])
    }

    /// Goes on until enough keys matched, the end was reached, or a second passed.
    pub async fn scan(&self, db: i64, pattern: &str, kind: &str, cursor: &str, want: usize) -> Result<Scan> {
        let begun = Instant::now();
        let mut cursor = if cursor.is_empty() { "0".to_string() } else { cursor.to_string() };
        let mut names: Vec<Vec<u8>> = Vec::new();
        loop {
            let mut c = cmd(&["SCAN", &cursor]);
            if !pattern.is_empty() && pattern != "*" {
                c.arg("MATCH").arg(pattern);
            }
            c.arg("COUNT").arg(500);
            if !kind.is_empty() {
                c.arg("TYPE").arg(kind);
            }
            let (next, list): (String, Vec<Vec<u8>>) = self.run(db, &c).await?;
            names.extend(list);
            cursor = next;
            if cursor == "0" || names.len() >= want.clamp(1, 5000) || begun.elapsed() > Duration::from_secs(1) {
                break;
            }
        }
        // SCAN may return a key twice.
        names.sort_unstable();
        names.dedup();
        let mut keys = Vec::with_capacity(names.len());
        for part in names.chunks(500) {
            let mut p = redis::pipe();
            for k in part {
                p.cmd("TYPE").arg(k).cmd("PTTL").arg(k);
            }
            let con = self.connections.lock().await.get(&db).cloned();
            let Some(mut con) = con else { return Err(Error::new(Kind::ConnectionLost, "The connection was lost.")) };
            let r: Vec<Value> = p.query_async(&mut con).await.map_err(error)?;
            for (k, v) in part.iter().zip(r.chunks(2)) {
                let kind = String::from_redis_value(v[0].clone()).unwrap_or_default();
                let ttl = i64::from_redis_value(v[1].clone()).unwrap_or(-1);
                // It expired between the two commands.
                if kind != "none" {
                    keys.push(KeyInfo { key: Bin::new(k.clone()), kind, ttl_ms: (ttl >= 0).then_some(ttl) });
                }
            }
        }
        Ok(Scan { keys, cursor })
    }

    pub async fn get(&self, db: i64, key: &Bin, next: Option<&str>, count: usize) -> Result<KeyValue> {
        let k = key.bytes()?;
        let on = |name: &str| {
            let mut c = redis::cmd(name);
            c.arg(&k);
            c
        };
        let kind: String = self.run(db, &on("TYPE")).await?;
        if kind == "none" {
            return Err(Error::new(Kind::NotFound, "This key does not exist any more."));
        }
        let ttl: i64 = self.run(db, &on("PTTL")).await?;
        let mut object = redis::cmd("OBJECT");
        object.arg("ENCODING").arg(&k);
        let mut memory = redis::cmd("MEMORY");
        memory.arg("USAGE").arg(&k);
        let mut out = KeyValue {
            key: key.clone(),
            ttl_ms: (ttl >= 0).then_some(ttl),
            length: 0,
            // Neither is essential, and some services do not allow them.
            encoding: self.run(db, &object).await.ok(),
            memory: self.run(db, &memory).await.ok(),
            text: None,
            entries: vec![],
            next: None,
            kind,
        };
        let count = count.clamp(1, 5000);
        let from: i64 = next.and_then(|n| n.parse().ok()).unwrap_or(0);
        let after = |seen: usize, length: i64| Some(from + seen as i64).filter(|n| seen > 0 && *n < length).map(|n| n.to_string());
        match out.kind.as_str() {
            "string" => {
                out.length = self.run(db, &on("STRLEN")).await?;
                if out.length <= MAX_STRING {
                    out.text = self.run::<Option<Vec<u8>>>(db, &on("GET")).await?.map(Bin::new);
                } else {
                    let part: Vec<u8> = self.run(db, on("GETRANGE").arg(0).arg(20_000)).await?;
                    out.entries.push(Entry { name: None, value: Bin::new(part) });
                }
            }
            "list" => {
                out.length = self.run(db, &on("LLEN")).await?;
                let v: Vec<Vec<u8>> = self.run(db, on("LRANGE").arg(from).arg(from + count as i64 - 1)).await?;
                out.next = after(v.len(), out.length);
                out.entries = v
                    .into_iter()
                    .enumerate()
                    .map(|(n, v)| Entry { name: Some(Bin::new((from + n as i64).to_string().into())), value: Bin::new(v) })
                    .collect();
            }
            "zset" => {
                out.length = self.run(db, &on("ZCARD")).await?;
                let v: Vec<Vec<u8>> = self.run(db, on("ZRANGE").arg(from).arg(from + count as i64 - 1).arg("WITHSCORES")).await?;
                out.next = after(v.len() / 2, out.length);
                out.entries = v
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| Entry { name: Some(Bin::new(p[1].clone())), value: Bin::new(p[0].clone()) })
                    .collect();
            }
            "hash" | "set" => {
                let hash = out.kind == "hash";
                out.length = self.run(db, &on(if hash { "HLEN" } else { "SCARD" })).await?;
                let (cursor, v): (String, Vec<Vec<u8>>) =
                    self.run(db, on(if hash { "HSCAN" } else { "SSCAN" }).arg(next.unwrap_or("0")).arg("COUNT").arg(count)).await?;
                out.next = (cursor != "0").then_some(cursor);
                out.entries = if hash {
                    v.as_chunks::<2>()
                        .0
                        .iter()
                        .map(|p| Entry { name: Some(Bin::new(p[0].clone())), value: Bin::new(p[1].clone()) })
                        .collect()
                } else {
                    v.into_iter().map(|v| Entry { name: None, value: Bin::new(v) }).collect()
                };
            }
            "stream" => {
                out.length = self.run(db, &on("XLEN")).await?;
                // Newest first
                let end = next.map_or("+".to_string(), |n| format!("({n}"));
                let v: Vec<(String, Vec<Vec<u8>>)> = self.run(db, on("XREVRANGE").arg(end).arg("-").arg("COUNT").arg(count)).await?;
                out.next = v.last().filter(|_| v.len() == count).map(|l| l.0.clone());
                for (id, f) in v {
                    let text: Vec<String> = f
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|p| format!("{}: {}", String::from_utf8_lossy(&p[0]), String::from_utf8_lossy(&p[1])))
                        .collect();
                    out.entries.push(Entry { name: Some(Bin::new(id.into())), value: Bin::new(text.join("\n").into()) });
                }
            }
            // Types of modules, such as JSON or time series
            _ => {}
        }
        Ok(out)
    }

    pub async fn change(&self, db: i64, key: &Bin, change: &Change) -> Result<()> {
        self.writable()?;
        let k = key.bytes()?;
        if k.is_empty() {
            return Err(Error::invalid("Enter a name for the key."));
        }
        let on = |name: &str| {
            let mut c = redis::cmd(name);
            c.arg(&k);
            c
        };
        let gone = || Error::new(Kind::Conflict, "This entry was changed or deleted in the meantime. Nothing was saved.");
        let create = matches!(
            change,
            Change::SetString { create: true, .. }
                | Change::HashSet { create: true, .. }
                | Change::ListPush { create: true, .. }
                | Change::SetAdd { create: true, .. }
                | Change::SortedAdd { create: true, .. }
                | Change::StreamAdd { create: true, .. }
        );
        let exists: bool = self.run(db, &on("EXISTS")).await?;
        if create && exists {
            return Err(Error::new(Kind::Conflict, "A key with this name already exists."));
        }
        if !create && !exists {
            return Err(Error::new(Kind::NotFound, "This key does not exist any more."));
        }
        match change {
            Change::SetString { value, create } => {
                let mut c = on("SET");
                c.arg(value.bytes()?);
                // KEEPTTL needs Redis 6.
                c.arg(if *create { "NX" } else { "KEEPTTL" });
                self.run::<Option<String>>(db, &c).await?.map(drop).ok_or_else(|| Error::new(Kind::Conflict, "A key with this name already exists."))
            }
            Change::HashSet { field, value, .. } => self.run::<Value>(db, on("HSET").arg(field.bytes()?).arg(value.bytes()?)).await.map(drop),
            Change::HashDelete { field } => self.some(db, on("HDEL").arg(field.bytes()?), gone).await,
            Change::ListPush { value, front, .. } => self.run::<Value>(db, on(if *front { "LPUSH" } else { "RPUSH" }).arg(value.bytes()?)).await.map(drop),
            Change::ListSet { index, expected, value } => {
                self.list(db, &k, "if redis.call('LINDEX',KEYS[1],ARGV[1])~=ARGV[2] then return 0 end redis.call('LSET',KEYS[1],ARGV[1],ARGV[3]) return 1", *index, expected, &value.bytes()?, gone).await
            }
            Change::ListDelete { index, expected } => {
                // Redis cannot remove by position, so the entry is marked first. Both steps are atomic in a script.
                let marker = format!("__bakudb_deleted_{:?}_{}", Instant::now(), std::process::id());
                self.list(db, &k, "if redis.call('LINDEX',KEYS[1],ARGV[1])~=ARGV[2] then return 0 end redis.call('LSET',KEYS[1],ARGV[1],ARGV[3]) redis.call('LREM',KEYS[1],1,ARGV[3]) return 1", *index, expected, marker.as_bytes(), gone).await
            }
            Change::SetAdd { member, .. } => self.run::<Value>(db, on("SADD").arg(member.bytes()?)).await.map(drop),
            Change::SetDelete { member } => self.some(db, on("SREM").arg(member.bytes()?), gone).await,
            Change::SortedAdd { member, score, .. } => self.run::<Value>(db, on("ZADD").arg(score.trim()).arg(member.bytes()?)).await.map(drop),
            Change::SortedDelete { member } => self.some(db, on("ZREM").arg(member.bytes()?), gone).await,
            Change::StreamAdd { fields, .. } => {
                if fields.is_empty() {
                    return Err(Error::invalid("A stream entry needs at least one field."));
                }
                let mut c = on("XADD");
                c.arg("*");
                for (f, v) in fields {
                    c.arg(f.bytes()?).arg(v.bytes()?);
                }
                self.run::<Value>(db, &c).await.map(drop)
            }
            Change::StreamDelete { id } => self.some(db, on("XDEL").arg(id), gone).await,
            Change::Expire { ttl_ms: Some(ms) } if *ms > 0 => self.some(db, on("PEXPIRE").arg(*ms), gone).await,
            Change::Expire { ttl_ms: Some(_) } => Err(Error::invalid("The time to live must be longer than 0.")),
            Change::Expire { ttl_ms: None } => self.run::<Value>(db, &on("PERSIST")).await.map(drop),
            Change::Rename { to } => match self.run::<i64>(db, on("RENAMENX").arg(to.bytes()?)).await? {
                1 => Ok(()),
                _ => Err(Error::new(Kind::Conflict, "A key with the new name already exists.")),
            },
            Change::Delete => self.some(db, &on("UNLINK"), gone).await,
        }
    }

    async fn some(&self, db: i64, c: &Cmd, none: impl Fn() -> Error) -> Result<()> {
        if self.run::<i64>(db, c).await? == 0 { Err(none()) } else { Ok(()) }
    }
    #[allow(clippy::too_many_arguments)]
    async fn list(
        &self,
        db: i64,
        key: &[u8],
        script: &str,
        index: i64,
        expected: &Bin,
        value: &[u8],
        none: impl Fn() -> Error,
    ) -> Result<()> {
        let mut c = redis::cmd("EVAL");
        c.arg(script).arg(1).arg(key).arg(index).arg(expected.bytes()?).arg(value);
        self.some(db, &c, none).await
    }

    /// Asks the server what a command does, instead of keeping a list that gets old.
    pub async fn check(&self, line: &str) -> Result<CommandCheck> {
        let words = arguments(line)?;
        let first = words.first().map(|w| String::from_utf8_lossy(w).to_uppercase()).ok_or_else(|| Error::invalid("Enter a command."))?;
        let second = words.get(1).map(|w| String::from_utf8_lossy(w).to_uppercase()).unwrap_or_default();
        let refused = match first.as_str() {
            "SELECT" => Some("Choose the database above the console instead."),
            "SUBSCRIBE" | "PSUBSCRIBE" | "SSUBSCRIBE" | "MONITOR" | "SYNC" | "PSYNC" => {
                Some("This command turns the connection into an endless stream, which the console cannot show.")
            }
            "AUTH" | "HELLO" | "RESET" | "QUIT" | "CLIENT" if first != "CLIENT" || matches!(second.as_str(), "REPLY" | "TRACKING") => {
                Some("The connection is managed by BakuDB. Change its profile instead.")
            }
            "MULTI" | "EXEC" | "WATCH" | "UNWATCH" | "DISCARD" => {
                Some("The connection is shared, so transactions are not available in the console. Use EVAL for steps that belong together.")
            }
            _ => None,
        }
        .map(Into::into);
        let mut out = CommandCheck { refused, ..Default::default() };
        let info: Value = self.run(self.default_db(), &cmd(&["COMMAND", "INFO", &first])).await.unwrap_or_default();
        let mut flags = Vec::new();
        collect(&info, &mut flags);
        let has = |f: &str| flags.iter().any(|x| x == f);
        // Without an answer the command counts as a change.
        let harmless = matches!(first.as_str(), "INFO" | "PING" | "ECHO" | "TIME" | "COMMAND" | "LASTSAVE")
            || (matches!(
                first.as_str(),
                "CONFIG" | "CLIENT" | "SLOWLOG" | "LATENCY" | "MEMORY" | "OBJECT" | "ACL" | "XINFO" | "PUBSUB" | "CLUSTER"
            ) && matches!(
                second.as_str(),
                "GET"
                    | "LIST"
                    | "INFO"
                    | "LEN"
                    | "USAGE"
                    | "STATS"
                    | "DOCTOR"
                    | "ENCODING"
                    | "FREQ"
                    | "IDLETIME"
                    | "REFCOUNT"
                    | "WHOAMI"
                    | "CAT"
                    | "STREAM"
                    | "GROUPS"
                    | "CONSUMERS"
                    | "CHANNELS"
                    | "NUMSUB"
                    | "NODES"
                    | "SHARDS"
                    | "SLOTS"
                    | "HELP"
                    | "LATEST"
                    | "HISTORY"
                    | "ID"
                    | "GETNAME"
            ));
        out.writes = !harmless && (has("write") || !has("readonly"));
        out.warning = match first.as_str() {
            "FLUSHALL" => Some("This deletes every key of every database.".into()),
            "FLUSHDB" => Some("This deletes every key of this database.".into()),
            "KEYS" => Some("KEYS reads all keys at once and blocks the server meanwhile. The key list uses SCAN instead.".into()),
            "SHUTDOWN" => Some("This stops the server.".into()),
            "DEL" | "UNLINK" | "RENAME" => Some("This deletes or replaces keys.".into()),
            _ if has("dangerous") && !harmless => Some("Redis lists this command as dangerous.".into()),
            _ if out.writes && has("admin") => Some("This changes the server itself.".into()),
            _ => None,
        };
        Ok(out)
    }

    /// Runs one line from the console and formats the answer.
    pub async fn command(&self, db: i64, line: &str) -> Result<String> {
        let check = self.check(line).await?;
        if let Some(r) = check.refused {
            return Err(Error::unsupported(r));
        }
        if self.profile.read_only && check.writes {
            return Err(Error::read_only());
        }
        let words = arguments(line)?;
        let mut c = Cmd::new();
        for w in &words {
            c.arg(w);
        }
        let mut out = String::new();
        // Blocking commands would hold up everything else on the shared connection.
        let mut own = self.open(db).await?;
        let v: Value = c.query_async(&mut own).await.map_err(error)?;
        format(&v, "", &mut out);
        Ok(out.trim_end().to_string())
    }
}

fn cmd(parts: &[&str]) -> Cmd {
    let mut c = Cmd::new();
    for p in parts {
        c.arg(*p);
    }
    c
}

fn collect(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Array(l) | Value::Set(l) => l.iter().for_each(|x| collect(x, out)),
        Value::SimpleString(s) => out.push(s.trim_start_matches('@').into()),
        Value::BulkString(b) => out.push(String::from_utf8_lossy(b).trim_start_matches('@').into()),
        _ => {}
    }
}

/// Splits a line like redis-cli does, with quotes and `\xff` escapes.
pub fn arguments(line: &str) -> Result<Vec<Vec<u8>>> {
    let mut out = Vec::new();
    let mut it = line.trim().chars().peekable();
    while it.peek().is_some() {
        let mut word: Vec<u8> = Vec::new();
        let mut quote = None;
        while let Some(c) = it.next() {
            let mut put = |c: char| word.extend(c.encode_utf8(&mut [0; 4]).as_bytes());
            match (quote, c) {
                (None, c) if c.is_whitespace() => break,
                (None, '"' | '\'') => quote = Some(c),
                (Some(q), c) if c == q => quote = None,
                (Some('"'), '\\') => match it.next() {
                    Some('n') => put('\n'),
                    Some('r') => put('\r'),
                    Some('t') => put('\t'),
                    Some('x') => {
                        let digits: String = it.by_ref().take(2).collect();
                        word.push(u8::from_str_radix(&digits, 16).map_err(|_| Error::invalid("\\x needs two hexadecimal digits."))?);
                    }
                    Some(c) => put(c),
                    None => {}
                },
                (_, c) => put(c),
            }
        }
        if quote.is_some() {
            return Err(Error::invalid("A quote is not closed."));
        }
        out.push(word);
        while it.peek().is_some_and(|c| c.is_whitespace()) {
            it.next();
        }
    }
    Ok(out)
}

/// The answer in the style of redis-cli
fn format(v: &Value, pad: &str, out: &mut String) {
    if out.len() > 1_000_000 {
        if !out.ends_with("(shortened)\n") {
            out.push_str("… (shortened)\n");
        }
        return;
    }
    let list = |items: &[Value], out: &mut String| {
        if items.is_empty() {
            out.push_str("(empty)\n");
        }
        let width = items.len().to_string().len();
        for (n, x) in items.iter().enumerate() {
            let head = format!("{:>width$}) ", n + 1);
            if n > 0 {
                out.push_str(pad);
            }
            out.push_str(&head);
            format(x, &format!("{pad}{}", " ".repeat(head.len())), out);
        }
    };
    match v {
        Value::Nil => out.push_str("(nil)\n"),
        Value::Int(i) => out.push_str(&format!("(integer) {i}\n")),
        Value::BulkString(b) => match std::str::from_utf8(b) {
            // Reports such as INFO are easier to read as they are.
            Ok(s) if s.contains('\n') && pad.is_empty() => out.push_str(&format!("{s}\n")),
            Ok(s) => out.push_str(&format!("{}\n", serde_json::to_string(s).unwrap_or_default())),
            Err(_) => out.push_str(&format!("(binary) {}\n", hex(b))),
        },
        Value::Array(l) | Value::Set(l) => list(l, out),
        Value::Push { data, .. } => list(data, out),
        Value::SimpleString(s) => out.push_str(&format!("{s}\n")),
        Value::Okay => out.push_str("OK\n"),
        Value::Map(m) => list(&m.iter().flat_map(|(a, b)| [a.clone(), b.clone()]).collect::<Vec<_>>(), out),
        Value::Attribute { data, .. } => format(data, pad, out),
        Value::Double(d) => out.push_str(&format!("(double) {d}\n")),
        Value::Boolean(b) => out.push_str(&format!("({b})\n")),
        Value::VerbatimString { text, .. } => out.push_str(&format!("{text}\n")),
        Value::ServerError(e) => out.push_str(&format!("(error) {} {}\n", e.code(), e.details().unwrap_or(""))),
        other => out.push_str(&format!("{other:?}\n")),
    }
}

/// Only used by tests that need a second user.
pub fn with_password(p: &str) -> Secrets {
    Secrets { password: Some(Secret::new(p.to_string())), ssh: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_like_redis_cli() {
        let a = arguments(r#" SET "a b" 'c\d'  "\x00\n" "" "#).unwrap();
        assert_eq!(a, [b"SET".to_vec(), b"a b".to_vec(), b"c\\d".to_vec(), b"\0\n".to_vec(), vec![]]);
        assert!(arguments("GET \"x").is_err());
    }
}
