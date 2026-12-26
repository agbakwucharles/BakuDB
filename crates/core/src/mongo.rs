//! The MongoDB workspace. Documents travel as Extended JSON, so that ObjectId, dates, Decimal128 and
//! 64-bit integers keep their type when they are edited.

use crate::{
    config::{Profile, TlsMode, expand_home},
    error::{Error, Kind, Result},
    manager::{Secrets, tunnel},
    model::*,
    ssh::{KnownHosts, Tunnel},
    tls,
};
use futures::TryStreamExt;
use mongodb::{
    Client, Collection, Cursor, IndexModel,
    bson::{Bson, Document, doc},
    error::{ErrorKind, WriteFailure},
    options::{ClientOptions, Credential, Tls, TlsOptions},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    io::Write,
    sync::Arc,
    time::{Duration, Instant},
};

/// Most bytes of documents kept for one page
const MAX_BYTES: usize = 32 * 1024 * 1024;

pub fn error(e: mongodb::error::Error) -> Error {
    let (kind, message, code) = match &*e.kind {
        ErrorKind::Authentication { message, .. } => (Kind::Auth, message.clone(), None),
        ErrorKind::Command(c) => {
            let kind = match c.code {
                18 => Kind::Auth,
                13 | 8000 => Kind::Permission,
                50 => Kind::Timeout,
                11601 => Kind::Cancelled,
                26 => Kind::NotFound,
                11000 => Kind::Conflict,
                _ => Kind::Database,
            };
            (kind, c.message.clone(), Some(c.code))
        }
        ErrorKind::Write(WriteFailure::WriteError(w)) => {
            let detail = w.details.as_ref().map(|d| format!(" {}", Bson::Document(d.clone()).into_relaxed_extjson())).unwrap_or_default();
            (Kind::Database, format!("{}{detail}", w.message), Some(w.code))
        }
        ErrorKind::ServerSelection { message, .. } => {
            let low = message.to_lowercase();
            if low.contains("certificate") || low.contains("tls") {
                return tls::explain(message);
            }
            (Kind::Network, message.clone(), None)
        }
        ErrorKind::DnsResolve { message, .. } => (Kind::Network, message.clone(), None),
        ErrorKind::Io(x) => (Kind::ConnectionLost, x.to_string(), None),
        _ => (Kind::Database, e.kind.to_string(), None),
    };
    let mut out = Error::new(kind, message);
    out.code = code.map(|c| c.to_string());
    if kind == Kind::ConnectionLost {
        out.hint = Some("If this was a change, it is not known whether it took effect. Check before you repeat it.".into());
    }
    out
}

// ---- Extended JSON ----

/// Plain numbers mean Int32 or a double with a fraction. Every other type is written out.
pub fn to_json(b: Bson) -> Value {
    match b {
        Bson::Document(d) => Value::Object(d.into_iter().map(|(k, v)| (k, to_json(v))).collect()),
        Bson::Array(a) => Value::Array(a.into_iter().map(to_json).collect()),
        Bson::Double(f) if f.is_finite() && f.fract() != 0.0 => f.into(),
        Bson::Int32(i) => i.into(),
        Bson::Int64(_) | Bson::Double(_) => b.into_canonical_extjson(),
        other => other.into_relaxed_extjson(),
    }
}

pub fn from_json(v: Value) -> Result<Bson> {
    fn check(v: &Value) -> Result<()> {
        match v {
            // Larger numbers would silently become a rounded double.
            Value::Number(n) if n.as_i64().is_none() && n.as_f64().is_some_and(|f| f.fract() == 0.0 && f.abs() > 9e15) => {
                Err(Error::invalid(format!(
                    "{n} has too many digits for a plain number. Write {{\"$numberLong\": \"…\"}} or {{\"$numberDecimal\": \"…\"}}."
                )))
            }
            Value::Array(a) => a.iter().try_for_each(check),
            Value::Object(o) => o.values().try_for_each(check),
            _ => Ok(()),
        }
    }
    check(&v)?;
    Bson::try_from(v).map_err(|e| Error::invalid(format!("This is not valid Extended JSON: {e}")))
}

pub fn document(what: &str, text: &str) -> Result<Document> {
    if text.trim().is_empty() {
        return Ok(Document::new());
    }
    let v: Value = serde_json::from_str(text).map_err(|e| {
        Error::invalid(format!("{what} is not valid JSON: {e}"))
            .hint("Names need double quotes. Types are written like {\"$oid\": \"…\"} or {\"$date\": \"2024-01-31T00:00:00Z\"}.")
    })?;
    match from_json(v)? {
        Bson::Document(d) => Ok(d),
        _ => Err(Error::invalid(format!("{what} has to be an object in curly brackets."))),
    }
}

fn pretty(d: Document) -> Result<String> {
    Ok(serde_json::to_string_pretty(&to_json(Bson::Document(d)))?)
}

// ---- types ----

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MongoInfo {
    pub version: String,
    /// `standalone`, `replicaSet` or `sharded`
    pub topology: String,
    pub encrypted: bool,
    pub databases: Vec<DbInfo>,
    pub notes: Vec<String>,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DbInfo {
    pub name: String,
    pub size_bytes: Option<i64>,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionInfo {
    pub name: String,
    /// `collection`, `view` or `timeseries`
    pub kind: String,
}
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Find {
    pub filter: String,
    pub projection: String,
    pub sort: String,
    pub skip: u64,
    pub limit: i64,
}
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Docs {
    /// Extended JSON, one text per document
    pub docs: Vec<String>,
    pub has_more: bool,
    pub duration_ms: f64,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "op")]
pub enum MongoChange {
    /// One document, or a list of them
    Insert {
        text: String,
    },
    /// `original` is the document as it was loaded.
    Replace {
        original: String,
        text: String,
    },
    Delete {
        original: String,
    },
    /// Deletes everything the filter matches.
    DeleteMany {
        filter: String,
    },
    CreateCollection,
    DropCollection,
    CreateIndex {
        keys: String,
        options: String,
    },
    DropIndex {
        name: String,
    },
}
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Changed {
    pub count: u64,
    /// `_id` of a new document, as Extended JSON
    pub id: Option<String>,
}

pub struct MongoDb {
    client: Client,
    pub profile: Profile,
    _tunnel: Option<Arc<Tunnel>>,
    /// The driver reads the client certificate again for each connection.
    _identity: Option<tempfile::NamedTempFile>,
}

impl MongoDb {
    pub async fn connect(profile: Profile, secrets: Secrets, known: KnownHosts) -> Result<(Self, MongoInfo)> {
        tls::install_provider();
        let p = &profile;
        let limit = Duration::from_secs(p.connect_timeout_secs);
        if p.is_srv() && p.ssh.is_some() {
            return Err(Error::unsupported("An address that names several servers cannot be used with an SSH tunnel.")
                .hint("Enter the host of one server."));
        }
        let t = tunnel(p, &secrets, &known).await?;
        let options: Vec<&str> = p.options.split('&').filter(|o| !o.is_empty() && *o != "srv=true").collect();
        let bracket = |h: &str| if h.contains(':') { format!("[{h}]") } else { h.to_string() };
        let mut host = match (&t, &p.socket) {
            (Some(t), _) => format!("127.0.0.1:{}", t.port),
            (_, Some(s)) => percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string(),
            _ if p.is_srv() => p.host.clone(),
            _ => format!("{}:{}", bracket(&p.host), p.port),
        };
        if !p.username.is_empty() {
            host = format!("{}@{host}", percent_encoding::utf8_percent_encode(&p.username, percent_encoding::NON_ALPHANUMERIC));
        }
        let uri = format!("mongodb{}://{host}/?{}", if p.is_srv() { "+srv" } else { "" }, options.join("&"));
        let mut o = ClientOptions::parse(&uri).await.map_err(error)?;
        o.app_name = Some("BakuDB".into());
        o.connect_timeout = Some(limit);
        o.server_selection_timeout = Some(limit);
        o.max_pool_size = Some(p.max_connections as u32);
        // Changes are never repeated silently.
        o.retry_writes = Some(false);
        if t.is_some() {
            // Other members of a replica set are not reachable through the tunnel.
            o.direct_connection = Some(true);
        }
        if p.username.is_empty() {
            o.credential = None;
        } else {
            let mut c = o.credential.take().unwrap_or_else(|| Credential::builder().username(p.username.clone()).build());
            c.password = secrets.password.as_ref().map(|s| s.to_string());
            if c.password.is_none() {
                return Err(Error::new(Kind::NeedsSecret, format!("Enter the password for {}.", p.username))
                    .data(serde_json::json!({ "secret": "password" })));
            }
            o.credential = Some(c);
        }
        let mut identity = None;
        o.tls = Some(match p.tls.mode {
            TlsMode::Disable | TlsMode::Prefer => Tls::Disabled,
            TlsMode::VerifyCa => {
                return Err(Error::unsupported("The MongoDB driver cannot check a certificate without its host name.")
                    .hint("Choose the full check."));
            }
            TlsMode::Verify if t.is_some() => {
                return Err(Error::unsupported("Through a tunnel the MongoDB driver would compare the certificate with 127.0.0.1.")
                    .hint("Choose “encrypt without checks” for TLS. The SSH tunnel itself is encrypted, and its host key was checked."));
            }
            mode => {
                let mut x = TlsOptions::default();
                x.ca_file_path = p.tls.ca_file.as_deref().map(expand_home);
                x.allow_invalid_certificates = Some(mode == TlsMode::Require);
                if let (Some(c), Some(k)) = (&p.tls.cert_file, &p.tls.key_file) {
                    // The driver wants both in one file. Temporary files are readable by their owner only.
                    let mut f = tempfile::Builder::new().prefix("bakudb-").suffix(".pem").tempfile()?;
                    for part in [c, k] {
                        f.write_all(&tls::read(part)?)?;
                        f.write_all(b"\n")?;
                    }
                    f.flush()?;
                    x.cert_key_file_path = Some(f.path().to_path_buf());
                    identity = Some(f);
                }
                Tls::Enabled(x)
            }
        });
        let encrypted = matches!(o.tls, Some(Tls::Enabled(_)));
        let client = Client::with_options(o).map_err(error)?;
        let me = Self { client, _tunnel: t, _identity: identity, profile };
        let info = me.info(encrypted).await?;
        Ok((me, info))
    }

    fn limit(&self) -> Option<Duration> {
        Some(self.profile.query_timeout_secs).filter(|n| *n > 0).map(Duration::from_secs)
    }
    fn writable(&self) -> Result<()> {
        if self.profile.read_only { Err(Error::read_only()) } else { Ok(()) }
    }
    fn collection(&self, db: &str, name: &str) -> Collection<Document> {
        self.client.database(db).collection(name)
    }
    async fn command(&self, db: &str, d: Document) -> Result<Document> {
        self.client.database(db).run_command(d).await.map_err(error)
    }

    async fn info(&self, encrypted: bool) -> Result<MongoInfo> {
        let build = self.command("admin", doc! { "buildInfo": 1 }).await?;
        let hello = self.command("admin", doc! { "hello": 1 }).await?;
        let topology = if hello.get_str("msg").is_ok_and(|m| m == "isdbgrid") {
            "sharded"
        } else if hello.contains_key("setName") {
            "replicaSet"
        } else {
            "standalone"
        };
        let mut notes = Vec::new();
        if hello.get_bool("secondary").unwrap_or(false) {
            notes.push("This is a secondary member. It refuses changes.".into());
        }
        Ok(MongoInfo {
            version: build.get_str("version").unwrap_or("").into(),
            topology: topology.into(),
            encrypted,
            databases: self.databases().await?,
            notes,
        })
    }

    pub async fn databases(&self) -> Result<Vec<DbInfo>> {
        match self.client.list_databases().await {
            Ok(l) => Ok(l.into_iter().map(|d| DbInfo { name: d.name, size_bytes: i64::try_from(d.size_on_disk).ok() }).collect()),
            // A user of one database may not list the others.
            Err(e) => match error(e) {
                e if e.kind == Kind::Permission && !self.profile.database.is_empty() => {
                    Ok(vec![DbInfo { name: self.profile.database.clone(), size_bytes: None }])
                }
                e => Err(e),
            },
        }
    }

    pub async fn collections(&self, db: &str) -> Result<Vec<CollectionInfo>> {
        let c = self.client.database(db).list_collections().await.map_err(error)?;
        let mut l: Vec<CollectionInfo> = c
            .map_ok(|c| CollectionInfo { name: c.name, kind: format!("{:?}", c.collection_type).to_lowercase() })
            .try_collect()
            .await
            .map_err(error)?;
        l.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(l)
    }

    /// Size and an estimate of the number of documents. Nothing is counted.
    pub async fn stats(&self, db: &str, name: &str) -> Result<Vec<(String, Option<i64>)>> {
        let s = self.command(db, doc! { "collStats": name }).await?;
        let n = |k: &str| s.get(k).and_then(|v| v.as_i64().or(v.as_i32().map(Into::into)).or(v.as_f64().map(|f| f as i64)));
        Ok(vec![
            ("documents".into(), n("count")),
            ("dataBytes".into(), n("size")),
            ("storageBytes".into(), n("storageSize")),
            ("indexBytes".into(), n("totalIndexSize")),
            ("averageBytes".into(), n("avgObjSize")),
        ])
    }

    async fn page(&self, mut c: Cursor<Document>, limit: usize) -> Result<Docs> {
        let start = Instant::now();
        let mut out = Docs::default();
        let mut bytes = 0;
        while let Some(d) = c.try_next().await.map_err(error)? {
            if out.docs.len() == limit || bytes > MAX_BYTES {
                out.has_more = true;
                break;
            }
            let t = pretty(d)?;
            bytes += t.len();
            out.docs.push(t);
        }
        out.duration_ms = start.elapsed().as_secs_f64() * 1000.0;
        Ok(out)
    }

    /// `tag` marks the operation, so that `cancel` finds it.
    pub async fn find(&self, db: &str, name: &str, f: &Find, tag: &str) -> Result<Docs> {
        let limit = f.limit.clamp(1, 5000);
        let start = Instant::now();
        let c = self.collection(db, name);
        let mut q = c.find(document("The filter", &f.filter)?).skip(f.skip).limit(limit + 1).comment(tag);
        let (p, s) = (document("The projection", &f.projection)?, document("The sort order", &f.sort)?);
        if !p.is_empty() {
            q = q.projection(p);
        }
        if !s.is_empty() {
            q = q.sort(s);
        }
        if let Some(t) = self.limit() {
            q = q.max_time(t);
        }
        let mut out = self.page(q.await.map_err(error)?, limit as usize).await?;
        out.duration_ms = start.elapsed().as_secs_f64() * 1000.0;
        Ok(out)
    }

    pub async fn count(&self, db: &str, name: &str, filter: &str, tag: &str) -> Result<u64> {
        let c = self.collection(db, name);
        let mut q = c.count_documents(document("The filter", filter)?).comment(tag);
        if let Some(t) = self.limit() {
            q = q.max_time(t);
        }
        q.await.map_err(error)
    }

    fn pipeline(&self, text: &str) -> Result<Vec<Document>> {
        let v: Value = serde_json::from_str(if text.trim().is_empty() { "[]" } else { text })
            .map_err(|e| Error::invalid(format!("The pipeline is not valid JSON: {e}")))?;
        let Bson::Array(a) = from_json(v)? else { return Err(Error::invalid("A pipeline is a list of stages in square brackets.")) };
        a.into_iter()
            .map(|s| match s {
                Bson::Document(d) => Ok(d),
                _ => Err(Error::invalid("Each stage has to be an object.")),
            })
            .collect()
    }

    pub async fn aggregate(&self, db: &str, name: &str, text: &str, limit: usize, tag: &str) -> Result<Docs> {
        let stages = self.pipeline(text)?;
        if stages.iter().any(|s| s.contains_key("$out") || s.contains_key("$merge")) {
            self.writable()?;
        }
        let start = Instant::now();
        let c = self.collection(db, name);
        let mut q = c.aggregate(stages).comment(tag);
        if let Some(t) = self.limit() {
            q = q.max_time(t);
        }
        let mut out = self.page(q.await.map_err(error)?, limit.clamp(1, 5000)).await?;
        out.duration_ms = start.elapsed().as_secs_f64() * 1000.0;
        Ok(out)
    }

    /// Stops operations of this user that carry the tag.
    pub async fn cancel(&self, tag: &str) -> Result<()> {
        let c = self
            .client
            .database("admin")
            .aggregate([
                doc! { "$currentOp": { "allUsers": false } },
                doc! { "$match": { "$or": [{ "command.comment": tag }, { "cursor.originatingCommand.comment": tag }] } },
            ])
            .await
            .map_err(error)?;
        let ops: Vec<Document> = c.try_collect().await.map_err(error)?;
        for o in ops {
            if let Some(id) = o.get("opid") {
                self.command("admin", doc! { "killOp": 1, "op": id.clone() }).await?;
            }
        }
        Ok(())
    }

    /// `measured` runs the query. Otherwise the server only plans it.
    pub async fn explain(&self, db: &str, name: &str, f: &Find, pipeline: Option<&str>, measured: bool) -> Result<String> {
        let c = match pipeline {
            Some(p) => {
                let stages = self.pipeline(p)?;
                if measured && stages.iter().any(|s| s.contains_key("$out") || s.contains_key("$merge")) {
                    return Err(Error::unsupported("This pipeline writes, so it cannot be measured without changing data."));
                }
                doc! { "aggregate": name, "pipeline": stages, "cursor": {} }
            }
            None => {
                let mut c =
                    doc! { "find": name, "filter": document("The filter", &f.filter)?, "limit": f.limit.max(1), "skip": f.skip as i64 };
                let s = document("The sort order", &f.sort)?;
                if !s.is_empty() {
                    c.insert("sort", s);
                }
                c
            }
        };
        pretty(self.command(db, doc! { "explain": c, "verbosity": if measured { "executionStats" } else { "queryPlanner" } }).await?)
    }

    pub async fn indexes(&self, db: &str, name: &str) -> Result<Vec<String>> {
        let mut c = self.client.database(db).run_cursor_command(doc! { "listIndexes": name }).await.map_err(error)?;
        let mut out = Vec::new();
        while let Some(d) = c.try_next().await.map_err(error)? {
            out.push(pretty(d)?);
        }
        Ok(out)
    }

    pub async fn change(&self, db: &str, name: &str, change: &MongoChange) -> Result<Changed> {
        self.writable()?;
        if name.trim().is_empty() {
            return Err(Error::invalid("Enter a name for the collection."));
        }
        let c = self.collection(db, name);
        let conflict = || Error::new(Kind::Conflict, "This document was changed or deleted in the meantime. Nothing was saved.");
        let mut out = Changed::default();
        match change {
            MongoChange::Insert { text } => {
                if text.trim_start().starts_with('[') {
                    let docs = self.pipeline(text).map_err(|e| {
                        Error::invalid(e.message.replace("The pipeline", "The list").replace("Each stage", "Each document"))
                    })?;
                    out.count = c.insert_many(docs).await.map_err(error)?.inserted_ids.len() as u64;
                } else {
                    let r = c.insert_one(document("The document", text)?).await.map_err(error)?;
                    (out.count, out.id) = (1, Some(to_json(r.inserted_id).to_string()));
                }
            }
            MongoChange::Replace { original, text } => {
                let (old, new) = (document("The original", original)?, document("The document", text)?);
                if new.get("_id") != old.get("_id") {
                    return Err(Error::invalid("The _id of a document cannot be changed.").hint("Insert it as a new document instead."));
                }
                out.count = c.replace_one(same(&old)?, new).await.map_err(error)?.matched_count;
                if out.count == 0 {
                    return Err(conflict());
                }
            }
            MongoChange::Delete { original } => {
                out.count = c.delete_one(same(&document("The original", original)?)?).await.map_err(error)?.deleted_count;
                if out.count == 0 {
                    return Err(conflict());
                }
            }
            MongoChange::DeleteMany { filter } => {
                out.count = c.delete_many(document("The filter", filter)?).await.map_err(error)?.deleted_count
            }
            MongoChange::CreateCollection => self.client.database(db).create_collection(name).await.map_err(error)?,
            MongoChange::DropCollection => c.drop().await.map_err(error)?,
            MongoChange::CreateIndex { keys, options } => {
                let keys = document("The index", keys)?;
                if keys.is_empty() {
                    return Err(Error::invalid("An index needs at least one field, for example {\"name\": 1}."));
                }
                let options = mongodb::bson::deserialize_from_document(document("The options", options)?)
                    .map_err(|e| Error::invalid(format!("The options are not valid: {e}")))?;
                c.create_index(IndexModel::builder().keys(keys).options(Some(options)).build()).await.map_err(error)?;
            }
            MongoChange::DropIndex { name } => c.drop_index(name).await.map_err(error)?,
        }
        Ok(out)
    }

    /// Runs any command. The server decides whether it is allowed.
    pub async fn console(&self, db: &str, text: &str) -> Result<String> {
        let d = document("The command", text)?;
        let first = d.keys().next().cloned().unwrap_or_default();
        const READS: &[&str] = &[
            "find",
            "count",
            "distinct",
            "listCollections",
            "listIndexes",
            "listDatabases",
            "dbStats",
            "collStats",
            "serverStatus",
            "buildInfo",
            "hello",
            "ping",
            "explain",
            "connectionStatus",
            "hostInfo",
            "getParameter",
            "currentOp",
            "top",
            "usersInfo",
            "rolesInfo",
            "dbHash",
            "validate",
            "replSetGetStatus",
            "getLog",
        ];
        if !READS.contains(&first.as_str()) {
            self.writable()?;
        }
        pretty(self.command(db, d).await?)
    }

    pub async fn metrics(&self) -> Result<Vec<Metric>> {
        let start = Instant::now();
        self.command("admin", doc! { "ping": 1 }).await?;
        let latency = start.elapsed().as_secs_f64() * 1000.0;
        let s = self.command("admin", doc! { "serverStatus": 1 }).await?;
        let get = |path: &str| {
            let mut d = &s;
            let mut parts = path.split('.').peekable();
            while let Some(p) = parts.next() {
                let v = d.get(p)?;
                if parts.peek().is_none() {
                    return v.as_f64().or(v.as_i64().map(|i| i as f64)).or(v.as_i32().map(Into::into));
                }
                d = v.as_document()?;
            }
            None
        };
        let ops = ["insert", "query", "update", "delete", "getmore", "command"]
            .iter()
            .filter_map(|o| get(&format!("opcounters.{o}")))
            .sum::<f64>();
        Ok(vec![
            Metric::new("latency", "Round trip", "ms", Some(latency)),
            Metric::new("connections", "Connections", "count", get("connections.current")),
            Metric::new("active", "Active operations", "count", get("globalLock.activeClients.total")),
            Metric::new("operations", "Operations", "total", Some(ops)),
            Metric::new("memory", "Resident memory", "bytes", get("mem.resident").map(|m| m * 1048576.0)),
            Metric::new("cache", "Cache in use", "bytes", get("wiredTiger.cache.bytes currently in the cache")),
            Metric::new("queued", "Waiting for a lock", "count", get("globalLock.currentQueue.total")),
        ])
    }
}

/// Matches the document only while it is exactly as it was loaded.
fn same(d: &Document) -> Result<Document> {
    let id = d.get("_id").ok_or_else(|| Error::unsupported("This document has no _id, so it cannot be identified."))?;
    let mut all = vec![doc! { "_id": { "$eq": id.clone() } }];
    for (k, v) in d.iter().filter(|(k, _)| *k != "_id") {
        // Names with dots or dollars need `$getField`, and regular expressions would be run instead of compared.
        all.push(
            doc! { "$expr": { "$eq": [{ "$getField": { "field": { "$literal": k }, "input": "$$ROOT" } }, { "$literal": v.clone() }] } },
        );
    }
    all.push(doc! { "$expr": { "$eq": [{ "$size": { "$objectToArray": "$$ROOT" } }, d.len() as i64] } });
    Ok(doc! { "$and": all })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_survive_editing() {
        let text = r#"{"a":5,"b":{"$numberLong":"5"},"c":{"$numberDouble":"5.0"},"d":1.5,"e":{"$numberDecimal":"0.10"},"f":{"$date":"2024-02-29T10:00:00.123Z"},"g":{"$oid":"65f000000000000000000001"},"h":[null,true,"x"],"i":{"$binary":{"base64":"AP8=","subType":"00"}}}"#;
        let d = document("x", text).unwrap();
        assert!(matches!(
            (d.get("a"), d.get("b"), d.get("c"), d.get("d")),
            (Some(Bson::Int32(5)), Some(Bson::Int64(5)), Some(Bson::Double(_)), Some(Bson::Double(_)))
        ));
        assert!(matches!(d.get("e"), Some(Bson::Decimal128(_))));
        assert_eq!(to_json(Bson::Document(d)).to_string(), text);
    }

    #[test]
    fn refuses_numbers_that_would_be_rounded() {
        assert!(document("x", r#"{"a": 12345678901234567890}"#).is_err());
        assert!(document("x", r#"{"a": 9007199254740993}"#).is_ok());
        assert!(document("x", "{a: 1}").unwrap_err().hint.is_some());
    }
}
