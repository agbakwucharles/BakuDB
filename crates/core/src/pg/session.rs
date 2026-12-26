use crate::{
    adapter::*,
    config::TlsMode,
    error::{Error, Kind, Result},
    model::*,
    sql::{self, Class},
    tls,
};
use async_trait::async_trait;
use bytes::BytesMut;
use futures::{SinkExt, StreamExt, future::BoxFuture};
use sha2::{Digest, Sha256, Sha384, Sha512};
use std::{
    pin::{Pin, pin},
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_postgres::{
    AsyncMessage, CancelToken, Client, Config, SimpleQueryMessage,
    config::SslMode,
    error::ErrorPosition,
    tls::{ChannelBinding, TlsConnect, TlsStream},
    types::{Format, IsNull, Kind as TypeKind, ToSql, Type, to_sql_checked},
};

/// Most bytes of rows kept for one result, whatever the row limit is
const MAX_RESULT_BYTES: usize = 64 * 1024 * 1024;

trait Duplex: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Duplex for T {}
/// A TCP or Unix socket
struct Raw(Box<dyn Duplex>);

macro_rules! forward_io {
    ($t:ty) => {
        impl AsyncRead for $t {
            fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
                Pin::new(&mut self.0).poll_read(cx, buf)
            }
        }
        impl AsyncWrite for $t {
            fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
                Pin::new(&mut self.0).poll_write(cx, buf)
            }
            fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
                Pin::new(&mut self.0).poll_flush(cx)
            }
            fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
                Pin::new(&mut self.0).poll_shutdown(cx)
            }
        }
    };
}
forward_io!(Raw);
forward_io!(Secure);

#[derive(Clone)]
struct Tls {
    config: Arc<rustls::ClientConfig>,
    name: rustls::pki_types::ServerName<'static>,
}
struct Secure(tokio_rustls::client::TlsStream<Raw>);

impl TlsConnect<Raw> for Tls {
    type Stream = Secure;
    type Error = std::io::Error;
    type Future = BoxFuture<'static, std::io::Result<Secure>>;
    fn connect(self, stream: Raw) -> Self::Future {
        Box::pin(async move { Ok(Secure(tokio_rustls::TlsConnector::from(self.config).connect(self.name, stream).await?)) })
    }
}
impl TlsStream for Secure {
    /// `tls-server-end-point` of RFC 5929: a hash of the certificate, with the hash of its signature
    fn channel_binding(&self) -> ChannelBinding {
        let Some(cert) = self.0.get_ref().1.peer_certificates().and_then(|c| c.first()) else { return ChannelBinding::none() };
        // OIDs of the signature algorithms that use SHA-384 and SHA-512, for RSA and ECDSA
        let has = |oid: &[u8]| cert.windows(oid.len()).any(|w| w == oid);
        let rsa = |n: u8| has(&[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, n]);
        let ecdsa = |n: u8| has(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, n]);
        // Certificates without a hash in their signature, such as Ed25519, have no defined binding.
        if rsa(12) || ecdsa(3) {
            ChannelBinding::tls_server_end_point(Sha384::digest(cert).to_vec())
        } else if rsa(13) || ecdsa(4) {
            ChannelBinding::tls_server_end_point(Sha512::digest(cert).to_vec())
        } else if rsa(11) || rsa(5) || ecdsa(2) {
            ChannelBinding::tls_server_end_point(Sha256::digest(cert).to_vec())
        } else {
            ChannelBinding::none()
        }
    }
}
async fn dial(t: &Target) -> Result<Raw> {
    let p = &t.profile;
    let limit = Duration::from_secs(p.connect_timeout_secs);
    let io = async {
        if let Some(dir) = &p.socket {
            #[cfg(unix)]
            {
                let path =
                    if dir.contains(".s.PGSQL.") { dir.clone() } else { format!("{}/.s.PGSQL.{}", dir.trim_end_matches('/'), p.port) };
                return Ok(Raw(Box::new(tokio::net::UnixStream::connect(path).await?)));
            }
            #[cfg(not(unix))]
            return Err(std::io::Error::other(format!("Unix sockets are not available on this system: {dir}")));
        }
        let s = tokio::net::TcpStream::connect(t.address()).await?;
        s.set_nodelay(true)?;
        Ok::<_, std::io::Error>(Raw(Box::new(s)))
    };
    match tokio::time::timeout(limit, io).await {
        Ok(Ok(s)) => Ok(s),
        Ok(Err(e)) => Err(Error::new(Kind::Network, format!("Could not reach {}: {e}", p.target()))),
        Err(_) => Err(Error::new(Kind::Timeout, format!("{} did not answer within {} seconds.", p.target(), limit.as_secs()))),
    }
}

struct PgCancel {
    token: CancelToken,
    target: Target,
    tls: Tls,
}
#[async_trait]
impl Cancel for PgCancel {
    async fn cancel(&self) -> Result<()> {
        let stream = dial(&self.target).await?;
        self.token.cancel_query_raw(stream, self.tls.clone()).await.map_err(error)
    }
}

/// A value sent as text. The server converts it to the type it inferred.
#[derive(Debug)]
struct TextParam(Option<String>);
impl ToSql for TextParam {
    fn to_sql(&self, _: &Type, out: &mut BytesMut) -> Result<IsNull, Box<dyn std::error::Error + Sync + Send>> {
        Ok(match &self.0 {
            None => IsNull::Yes,
            Some(s) => {
                out.extend_from_slice(s.as_bytes());
                IsNull::No
            }
        })
    }
    fn accepts(_: &Type) -> bool {
        true
    }
    fn encode_format(&self, _: &Type) -> Format {
        Format::Text
    }
    to_sql_checked!();
}

fn text_params(params: &[Param]) -> Vec<(TextParam, Type)> {
    params
        .iter()
        .map(|p| {
            let v = match p {
                Param::Null => None,
                Param::Text(s) => Some(s.clone()),
                Param::Bytes(b) => Some(format!("\\x{}", hex(b))),
            };
            // An unknown type is inferred from where the parameter is used, like a quoted literal.
            (TextParam(v), Type::UNKNOWN)
        })
        .collect()
}

/// Dropping it before `copy_end` aborts the COPY.
pub type CopySink = Pin<Box<tokio_postgres::CopyInSink<bytes::Bytes>>>;

pub struct PgSession {
    client: Client,
    cancel: Arc<PgCancel>,
    notices: Arc<Mutex<Vec<Notice>>>,
    tx: TxState,
    pub pooled: bool,
}

impl PgSession {
    pub async fn connect(t: &Target) -> Result<Self> {
        let p = &t.profile;
        let mut c = Config::new();
        c.user(if p.username.is_empty() { "postgres" } else { &p.username })
            .dbname(if p.database.is_empty() { "postgres" } else { &p.database })
            .application_name("BakuDB")
            .ssl_mode(match p.tls.mode {
                TlsMode::Disable => SslMode::Disable,
                TlsMode::Prefer => SslMode::Prefer,
                _ => SslMode::Require,
            });
        if p.socket.is_some() {
            c.ssl_mode(SslMode::Disable);
        }
        if let Some(pw) = &t.password {
            c.password(pw.as_bytes());
        }
        let tls = Tls { config: Arc::new(tls::client_config(&p.tls)?), name: tls::server_name(&p.host)? };
        let stream = dial(t).await?;
        let limit = Duration::from_secs(p.connect_timeout_secs);
        let (client, mut connection) = tokio::time::timeout(limit, c.connect_raw(stream, tls.clone()))
            .await
            .map_err(|_| Error::new(Kind::Timeout, "The server accepted the connection, but the login did not finish in time."))?
            .map_err(|e| {
                let text = chain(&e);
                if text.contains("password missing") {
                    Error::new(Kind::NeedsSecret, format!("Enter the password for {}.", p.username))
                        .data(serde_json::json!({"secret": "password"}))
                } else if text.contains("server does not support TLS") {
                    Error::new(Kind::Tls, "The server does not offer an encrypted connection.")
                        .hint("Choose “No encryption” under TLS only if you trust the network in between.")
                } else if e.as_db_error().is_none() && (text.contains("certificate") || text.contains("TLS")) {
                    tls::explain(&text)
                } else {
                    error(e)
                }
            })?;
        let notices: Arc<Mutex<Vec<Notice>>> = Arc::default();
        tokio::spawn({
            let notices = notices.clone();
            async move {
                loop {
                    let next = std::future::poll_fn(|cx| connection.poll_message(cx)).await;
                    match next {
                        Some(Ok(AsyncMessage::Notice(n))) => {
                            let mut list = notices.lock().unwrap();
                            // A loop that raises notices must not fill the memory.
                            if list.len() < 500 {
                                let extra = n.detail().map(|d| format!("\n{d}")).unwrap_or_default();
                                list.push(Notice { severity: n.severity().into(), message: format!("{}{extra}", n.message()) });
                            }
                        }
                        Some(Ok(AsyncMessage::Notification(n))) => {
                            let mut list = notices.lock().unwrap();
                            if list.len() < 500 {
                                list.push(Notice { severity: "NOTIFY".into(), message: format!("{}: {}", n.channel(), n.payload()) });
                            }
                        }
                        Some(Ok(_)) => {}
                        Some(Err(e)) => {
                            log::info!("A PostgreSQL connection ended: {}", chain(&e));
                            break;
                        }
                        None => break,
                    }
                }
            }
        });
        let cancel = Arc::new(PgCancel { token: client.cancel_token(), target: t.clone(), tls });
        let mut s = Self { client, cancel, notices, tx: TxState::None, pooled: false };
        // Fixed output formats keep values readable and exact, whatever the server's defaults are.
        let mut setup = String::from(
            "SET DateStyle = 'ISO, MDY'; SET IntervalStyle = 'postgres'; SET bytea_output = 'hex'; SET extra_float_digits = 1; SET client_encoding = 'UTF8';",
        );
        if p.read_only {
            setup.push_str("SET default_transaction_read_only = on;");
        }
        if let Err(e) = s.client.batch_execute(&setup).await {
            // Some poolers accept no session settings. Writing must then be refused by BakuDB alone.
            log::warn!("Session settings were not accepted: {}", chain(&e));
            s.pooled = true;
        }
        Ok(s)
    }

    pub async fn copy_in(&mut self, statement: &str) -> Result<CopySink> {
        Ok(Box::pin(self.client.copy_in::<_, bytes::Bytes>(statement).await.map_err(error)?))
    }
    pub async fn copy_send(sink: &mut CopySink, data: Vec<u8>) -> Result<()> {
        sink.send(data.into()).await.map_err(error)
    }
    pub async fn copy_end(mut sink: CopySink) -> Result<()> {
        sink.as_mut().finish().await.map(drop).map_err(error)
    }

    fn take_notices(&self) -> Vec<Notice> {
        std::mem::take(&mut *self.notices.lock().unwrap())
    }

    async fn describe(&self, sql: &str) -> Result<Vec<Column>, tokio_postgres::Error> {
        let st = self.client.prepare(sql).await?;
        if !st.params().is_empty() {
            // Reported by the caller, which knows how to ask for values.
            return Ok(vec![]);
        }
        Ok(st
            .columns()
            .iter()
            .map(|c| Column { name: c.name().into(), type_name: type_name(c.type_()), category: category(c.type_()) })
            .collect())
    }

    /// Reads a simple query. With `types` the text values are refined, for example `t` to `true`.
    async fn read(&self, sql: &str, types: Option<&[Column]>, limit: usize, skip: usize) -> Result<RunOutput> {
        let mut out = RunOutput::default();
        let stream = self.client.simple_query_raw(sql).await.map_err(error)?;
        let mut stream = pin!(stream);
        let mut bytes = 0;
        while let Some(m) = stream.next().await {
            match m.map_err(error)? {
                SimpleQueryMessage::RowDescription(cols) => {
                    out.columns = columns(&cols.iter().map(|c| c.name().to_string()).collect::<Vec<_>>(), types);
                }
                SimpleQueryMessage::Row(r) => {
                    if out.rows.len() >= limit || bytes > MAX_RESULT_BYTES {
                        out.truncated = true;
                        continue;
                    }
                    let row: Row = (0..r.len()).map(|n| refine(r.get(n), out.columns.get(n))).collect();
                    bytes += row.iter().map(Cell::size).sum::<usize>();
                    out.rows.push(row);
                }
                SimpleQueryMessage::CommandComplete(n) if skip == 0 => out.affected = Some(n),
                _ => {}
            }
        }
        Ok(out)
    }

    async fn run_inner(&mut self, sql: &str, limit: usize) -> Result<RunOutput> {
        let st = sql::split(Engine::Postgres, sql).into_iter().next().ok_or_else(|| Error::invalid("There is no statement to run."))?;
        let upper = st.text.to_uppercase();
        if st.verb == "COPY" && (upper.contains("STDIN") || upper.contains("STDOUT")) {
            return Err(Error::unsupported("COPY FROM STDIN and COPY TO STDOUT need a data stream.").hint("Use Import or Export instead."));
        }
        let types = match self.describe(sql).await {
            Ok(c) => Some(c),
            Err(e) => {
                let code = e.code().map(|c| c.code().to_string()).unwrap_or_default();
                // Transaction poolers mix up prepared statements. The query still runs, without column types.
                if !matches!(code.as_str(), "42P05" | "26000" | "08P01" | "0A000") {
                    return Err(error(e));
                }
                self.pooled = true;
                None
            }
        };
        let returns_rows = types.as_ref().is_none_or(|t| !t.is_empty());
        let cursor =
            st.class == Class::Read && matches!(st.verb.as_str(), "SELECT" | "WITH" | "VALUES" | "TABLE") && returns_rows && limit > 0;
        if !cursor {
            return self.read(sql, types.as_deref(), limit, 0).await;
        }
        // A cursor stops the server after the wanted rows instead of sending everything.
        let head = "DECLARE bakudb_result NO SCROLL CURSOR FOR\n";
        let tail = format!("\n;FETCH FORWARD {} FROM bakudb_result;CLOSE bakudb_result", limit + 1);
        let own_tx = self.tx == TxState::None;
        let (begin, end) = if own_tx { ("BEGIN;", ";COMMIT") } else { ("", "") };
        let result = self.read(&format!("{begin}{head}{sql}{tail}{end}"), types.as_deref(), limit, 1).await;
        match result {
            Err(mut e) => {
                if own_tx {
                    let _ = self.client.batch_execute("ROLLBACK").await;
                }
                e.position = e.position.and_then(|p| p.checked_sub(begin.len() + head.len()));
                Err(e)
            }
            Ok(out) => Ok(out),
        }
    }

    fn track(&mut self, st: Option<&sql::Statement>, ok: bool) {
        if !ok {
            if self.tx == TxState::Active {
                self.tx = TxState::Failed;
            }
            return;
        }
        let Some(st) = st.filter(|s| s.class == Class::Transaction) else { return };
        let chain = st.text.to_uppercase().contains("AND CHAIN");
        self.tx = match st.verb.as_str() {
            "BEGIN" | "START" | "ROLLBACK TO" => TxState::Active,
            "COMMIT" | "END" | "ROLLBACK" | "ABORT" | "PREPARE" if !chain => TxState::None,
            "COMMIT" | "END" | "ROLLBACK" | "ABORT" => TxState::Active,
            _ => self.tx,
        };
    }
}

fn columns(names: &[String], types: Option<&[Column]>) -> Vec<Column> {
    match types {
        Some(t) if t.len() == names.len() => t.to_vec(),
        _ => names.iter().map(|n| Column { name: n.clone(), type_name: String::new(), category: Category::Text }).collect(),
    }
}

fn refine(v: Option<&str>, c: Option<&Column>) -> Cell {
    let Some(v) = v else { return Cell::Null };
    match c.map(|c| c.category) {
        Some(Category::Bool) if v == "t" => Cell::Text("true".into()),
        Some(Category::Bool) if v == "f" => Cell::Text("false".into()),
        Some(Category::Binary) => match v.strip_prefix("\\x").and_then(unhex) {
            Some(b) => Cell::Bytes(b),
            None => Cell::Text(v.into()),
        },
        _ => Cell::Text(v.into()),
    }
}

fn type_name(t: &Type) -> String {
    match t.kind() {
        TypeKind::Array(inner) => format!("{}[]", type_name(inner)),
        _ => match t.name() {
            "int2" => "smallint",
            "int4" => "integer",
            "int8" => "bigint",
            "float4" => "real",
            "float8" => "double precision",
            "bool" => "boolean",
            "bpchar" => "character",
            n => n,
        }
        .into(),
    }
}

pub fn category(t: &Type) -> Category {
    match t.kind() {
        TypeKind::Array(_) => return Category::Array,
        TypeKind::Enum(_) => return Category::Enum,
        TypeKind::Domain(inner) => return category(inner),
        _ => {}
    }
    category_of(t.name())
}

pub fn category_of(name: &str) -> Category {
    match name {
        n if n.ends_with("[]") || n.starts_with('_') => Category::Array,
        "smallint" | "integer" | "bigint" | "real" | "double precision" | "int2" | "int4" | "int8" | "float4" | "float8" | "money"
        | "oid" => Category::Number,
        n if n.starts_with("numeric") => Category::Number,
        "boolean" | "bool" => Category::Bool,
        "json" | "jsonb" => Category::Json,
        "bytea" => Category::Binary,
        "uuid" => Category::Uuid,
        "date" => Category::Date,
        n if n.starts_with("time") => Category::Date,
        "text" | "name" | "citext" | "bpchar" | "varchar" | "unknown" => Category::Text,
        n if n.starts_with("character") => Category::Text,
        _ => Category::Other,
    }
}

/// Generated queries select text. A few simple types are accepted for convenience.
fn typed_cell(r: &tokio_postgres::Row, n: usize) -> Result<Cell> {
    let get = |e: tokio_postgres::Error| Error::internal(chain(&e));
    let t = r.columns()[n].type_();
    let text = |v: Option<String>| v.map_or(Cell::Null, Cell::Text);
    Ok(match *t {
        Type::BOOL => text(r.try_get::<_, Option<bool>>(n).map_err(get)?.map(|v| v.to_string())),
        Type::INT2 => text(r.try_get::<_, Option<i16>>(n).map_err(get)?.map(|v| v.to_string())),
        Type::INT4 => text(r.try_get::<_, Option<i32>>(n).map_err(get)?.map(|v| v.to_string())),
        Type::INT8 => text(r.try_get::<_, Option<i64>>(n).map_err(get)?.map(|v| v.to_string())),
        Type::OID => text(r.try_get::<_, Option<u32>>(n).map_err(get)?.map(|v| v.to_string())),
        Type::FLOAT8 => text(r.try_get::<_, Option<f64>>(n).map_err(get)?.map(|v| v.to_string())),
        Type::BYTEA => r.try_get::<_, Option<Vec<u8>>>(n).map_err(get)?.map_or(Cell::Null, Cell::Bytes),
        _ => text(r.try_get::<_, Option<String>>(n).map_err(get)?),
    })
}

#[async_trait]
impl Session for PgSession {
    fn canceller(&self) -> Arc<dyn Cancel> {
        self.cancel.clone()
    }
    fn is_closed(&self) -> bool {
        self.client.is_closed()
    }
    fn as_postgres(&mut self) -> Option<&mut PgSession> {
        Some(self)
    }

    async fn run(&mut self, text: &str, limit: usize) -> Result<RunOutput> {
        self.take_notices();
        let st = sql::split(Engine::Postgres, text).into_iter().next();
        let result = self.run_inner(text, limit).await;
        self.track(st.as_ref(), result.is_ok());
        let mut out = result?;
        out.notices = self.take_notices();
        Ok(out)
    }

    async fn fetch(&mut self, sql: &str, params: &[Param]) -> Result<Vec<Row>> {
        let stream = self.client.query_typed_raw(sql, text_params(params)).await.map_err(error)?;
        let mut stream = pin!(stream);
        let mut rows = Vec::new();
        while let Some(r) = stream.next().await {
            let r = r.map_err(error)?;
            rows.push((0..r.len()).map(|n| typed_cell(&r, n)).collect::<Result<Row>>()?);
        }
        Ok(rows)
    }

    async fn exec(&mut self, sql: &str, params: &[Param]) -> Result<u64> {
        let st = sql::split(Engine::Postgres, sql).into_iter().next();
        let result = if params.is_empty() {
            self.read(sql, None, 0, 0).await.map(|o| o.affected.unwrap_or(0))
        } else {
            async {
                let stream = self.client.query_typed_raw(sql, text_params(params)).await.map_err(error)?;
                let mut stream = pin!(stream);
                while let Some(r) = stream.next().await {
                    r.map_err(error)?;
                }
                Ok(stream.rows_affected().unwrap_or(0))
            }
            .await
        };
        self.track(st.as_ref(), result.is_ok());
        result
    }

    async fn stream(&mut self, sql: &str, params: &[Param], out: ChunkSender) -> Result<()> {
        const CHUNK: usize = 500;
        let mut rows = Vec::with_capacity(CHUNK);
        if params.is_empty() {
            let types = self.describe(sql).await.map_err(error)?;
            let stream = self.client.simple_query_raw(sql).await.map_err(error)?;
            let mut stream = pin!(stream);
            let mut open = true;
            while let Some(m) = stream.next().await {
                match m.map_err(error)? {
                    SimpleQueryMessage::RowDescription(_) => open &= out.send(Chunk::Columns(types.clone())).await.is_ok(),
                    SimpleQueryMessage::Row(r) if open => {
                        rows.push((0..r.len()).map(|n| refine(r.get(n), types.get(n))).collect());
                        if rows.len() == CHUNK {
                            open = out.send(Chunk::Rows(std::mem::take(&mut rows))).await.is_ok();
                            if !open {
                                let _ = self.cancel.cancel().await;
                            }
                        }
                    }
                    _ => {}
                }
            }
        } else {
            let stream = self.client.query_typed_raw(sql, text_params(params)).await.map_err(error)?;
            let mut stream = pin!(stream);
            let mut first = true;
            while let Some(r) = stream.next().await {
                let r = r.map_err(error)?;
                if std::mem::take(&mut first) {
                    let cols = r.columns().iter().map(|c| Column {
                        name: c.name().into(),
                        type_name: type_name(c.type_()),
                        category: category(c.type_()),
                    });
                    let _ = out.send(Chunk::Columns(cols.collect())).await;
                }
                rows.push((0..r.len()).map(|n| typed_cell(&r, n)).collect::<Result<Row>>()?);
                if rows.len() == CHUNK && out.send(Chunk::Rows(std::mem::take(&mut rows))).await.is_err() {
                    let _ = self.cancel.cancel().await;
                }
            }
        }
        if !rows.is_empty() {
            let _ = out.send(Chunk::Rows(rows)).await;
        }
        Ok(())
    }

    async fn tx_state(&mut self) -> Result<TxState> {
        // Outside a transaction block both clocks are the same reading.
        match self.client.simple_query("SELECT now() <> statement_timestamp()").await {
            Ok(m) => {
                let active = m.iter().any(|m| matches!(m, SimpleQueryMessage::Row(r) if r.get(0) == Some("t")));
                self.tx = if active { TxState::Active } else { TxState::None };
            }
            Err(e) if e.code().is_some_and(|c| c.code() == "25P02") => self.tx = TxState::Failed,
            Err(e) => return Err(error(e)),
        }
        Ok(self.tx)
    }
}

fn chain(e: &tokio_postgres::Error) -> String {
    let mut text = e.to_string();
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        let s_text = s.to_string();
        if !text.contains(&s_text) {
            text = format!("{text}: {s_text}");
        }
        source = s.source();
    }
    text
}

pub fn error(e: tokio_postgres::Error) -> Error {
    let Some(db) = e.as_db_error() else {
        let text = chain(&e);
        let lost = e.is_closed()
            || ["connection closed", "reset by peer", "Broken pipe", "unexpected end of file", "error communicating"]
                .iter()
                .any(|m| text.contains(m));
        return if lost {
            Error::new(Kind::ConnectionLost, format!("The connection to the server was lost: {text}"))
        } else {
            Error::new(Kind::Database, text)
        };
    };
    let code = db.code().code();
    let kind = match code {
        "57014" => Kind::Cancelled,
        "57P01" | "57P02" | "57P03" => Kind::ConnectionLost,
        "28P01" | "28000" => Kind::Auth,
        "42501" => Kind::Permission,
        "25006" => Kind::ReadOnly,
        "55P03" => Kind::Locked,
        "53300" => Kind::Exhausted,
        "0A000" => Kind::Unsupported,
        "3D000" => Kind::NotFound,
        _ => Kind::Database,
    };
    let mut out = Error::new(kind, db.message());
    out.code = Some(code.into());
    out.detail = db.detail().map(Into::into);
    out.hint = db.hint().map(Into::into);
    if let Some(ErrorPosition::Original(p)) = db.position() {
        out.position = (*p as usize).checked_sub(1);
    }
    if let (Some(c), Some(t)) = (db.constraint(), db.table()) {
        out.data = Some(serde_json::json!({ "constraint": c, "table": t, "schema": db.schema() }));
    }
    match code {
        "53300" => out.hint = Some("The server has no free connections. Close some, or use the provider's connection pooler.".into()),
        "28000" if db.message().contains("no encryption") => {
            out.hint = Some("The server only accepts encrypted connections. Change the TLS setting.".into())
        }
        _ => {}
    }
    out
}
