use crate::{
    adapter::*,
    config::{TlsMode, expand_home},
    error::{Error, Kind, Result},
    model::*,
    sql, tls,
};
use async_trait::async_trait;
use mysql_async::{
    ClientIdentity, Conn, Opts, OptsBuilder, SslOpts, Value,
    consts::{ColumnFlags, ColumnType, StatusFlags},
    prelude::*,
};
use std::{sync::Arc, time::Duration};

const MAX_RESULT_BYTES: usize = 64 * 1024 * 1024;

pub struct MysqlSession {
    conn: Conn,
    cancel: Arc<Kill>,
}

struct Kill {
    opts: Opts,
    id: u32,
}
#[async_trait]
impl Cancel for Kill {
    async fn cancel(&self) -> Result<()> {
        let mut c = Conn::new(self.opts.clone()).await.map_err(error)?;
        let r = c.query_drop(format!("KILL QUERY {}", self.id)).await;
        let _ = c.disconnect().await;
        r.map_err(error)
    }
}

pub fn error(e: mysql_async::Error) -> Error {
    use mysql_async::Error as E;
    match e {
        E::Server(s) => {
            let kind = match s.code {
                1317 | 1968 | 3024 => Kind::Cancelled,
                1045 | 1698 | 1251 => Kind::Auth,
                1044 | 1142 | 1143 | 1227 | 1370 => Kind::Permission,
                1040 | 1203 | 1226 => Kind::Exhausted,
                1205 | 1213 | 3572 => Kind::Locked,
                1290 | 1792 | 1836 => Kind::ReadOnly,
                1049 | 1146 => Kind::NotFound,
                1053 => Kind::ConnectionLost,
                _ => Kind::Database,
            };
            let mut out = Error::new(kind, s.message);
            out.code = Some(format!("{} ({})", s.code, s.state));
            if s.code == 1213 {
                out.hint = Some("The server ended a deadlock by rolling back this transaction. Run it again from the start.".into());
            }
            out
        }
        E::Io(e) => {
            let text = e.to_string();
            if text.contains("certificate") || text.contains("TLS") || text.contains("tls") {
                tls::explain(&text)
            } else {
                Error::new(Kind::ConnectionLost, format!("The connection to the server failed: {text}"))
            }
        }
        E::Driver(d) => {
            let text = d.to_string();
            if text.contains("onnection") {
                Error::new(Kind::ConnectionLost, format!("The connection to the server was lost: {text}"))
            } else if text.contains("SSL") || text.contains("ssl") || text.contains("TLS") {
                Error::new(Kind::Tls, "The server does not offer an encrypted connection.")
                    .hint("Choose “No encryption” under TLS only if you trust the network in between.")
            } else {
                Error::new(Kind::Database, text)
            }
        }
        other => Error::new(Kind::Network, other.to_string()),
    }
}

fn options(t: &Target, encrypted: bool) -> Result<Opts> {
    let p = &t.profile;
    let (host, port) = t.address();
    let mut b = OptsBuilder::default()
        .ip_or_hostname(host)
        .tcp_port(port)
        .user(Some(&p.username))
        .pass(t.password.as_ref().map(|s| s.to_string()))
        .db_name(Some(&p.database).filter(|d| !d.is_empty()))
        .prefer_socket(false)
        .tcp_keepalive(Some(Duration::from_secs(30)))
        // An update that changes nothing still counts the row it found.
        .client_found_rows(true)
        .stmt_cache_size(0)
        .init(vec!["SET NAMES utf8mb4"]);
    if let Some(s) = &p.socket {
        b = b.socket(Some(s)).prefer_socket(true);
    }
    if encrypted {
        let mut ssl = SslOpts::default();
        if let Some(ca) = &p.tls.ca_file {
            ssl = ssl.with_root_certs(vec![expand_home(ca).into()]).with_disable_built_in_roots(true);
        }
        if let (Some(cert), Some(key)) = (&p.tls.cert_file, &p.tls.key_file) {
            ssl = ssl.with_client_identity(Some(ClientIdentity::new(expand_home(cert).into(), expand_home(key).into())));
        }
        match p.tls.mode {
            TlsMode::VerifyCa => ssl = ssl.with_danger_skip_domain_validation(true),
            TlsMode::Require | TlsMode::Prefer => ssl = ssl.with_danger_accept_invalid_certs(true).with_danger_skip_domain_validation(true),
            _ => {}
        }
        if t.tunnel.is_some() {
            ssl = ssl.with_danger_tls_hostname_override(Some(p.host.clone()));
        }
        b = b.ssl_opts(ssl);
    }
    Ok(b.into())
}

fn is_binary(c: &mysql_async::Column) -> bool {
    use ColumnType::*;
    // Character set 63 marks bytes rather than text.
    c.character_set() == 63
        && matches!(
            c.column_type(),
            MYSQL_TYPE_STRING
                | MYSQL_TYPE_VAR_STRING
                | MYSQL_TYPE_VARCHAR
                | MYSQL_TYPE_TINY_BLOB
                | MYSQL_TYPE_BLOB
                | MYSQL_TYPE_MEDIUM_BLOB
                | MYSQL_TYPE_LONG_BLOB
        )
        || matches!(c.column_type(), MYSQL_TYPE_GEOMETRY | MYSQL_TYPE_BIT | MYSQL_TYPE_VECTOR)
}

fn column(c: &mysql_async::Column) -> Column {
    use ColumnType::*;
    let bin = is_binary(c);
    let f = c.flags();
    let (name, category) = match c.column_type() {
        MYSQL_TYPE_TINY if c.column_length() == 1 => ("tinyint(1)", Category::Bool),
        MYSQL_TYPE_TINY => ("tinyint", Category::Number),
        MYSQL_TYPE_SHORT => ("smallint", Category::Number),
        MYSQL_TYPE_INT24 => ("mediumint", Category::Number),
        MYSQL_TYPE_LONG => ("int", Category::Number),
        MYSQL_TYPE_LONGLONG => ("bigint", Category::Number),
        MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL => ("decimal", Category::Number),
        MYSQL_TYPE_FLOAT => ("float", Category::Number),
        MYSQL_TYPE_DOUBLE => ("double", Category::Number),
        MYSQL_TYPE_YEAR => ("year", Category::Number),
        MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE => ("date", Category::Date),
        MYSQL_TYPE_DATETIME | MYSQL_TYPE_DATETIME2 => ("datetime", Category::Date),
        MYSQL_TYPE_TIMESTAMP | MYSQL_TYPE_TIMESTAMP2 => ("timestamp", Category::Date),
        MYSQL_TYPE_TIME | MYSQL_TYPE_TIME2 => ("time", Category::Date),
        MYSQL_TYPE_JSON => ("json", Category::Json),
        MYSQL_TYPE_BIT => ("bit", Category::Binary),
        MYSQL_TYPE_GEOMETRY => ("geometry", Category::Binary),
        MYSQL_TYPE_VECTOR => ("vector", Category::Binary),
        _ if f.contains(ColumnFlags::ENUM_FLAG) => ("enum", Category::Enum),
        _ if f.contains(ColumnFlags::SET_FLAG) => ("set", Category::Text),
        MYSQL_TYPE_TINY_BLOB | MYSQL_TYPE_BLOB | MYSQL_TYPE_MEDIUM_BLOB | MYSQL_TYPE_LONG_BLOB => {
            if bin {
                ("blob", Category::Binary)
            } else {
                ("text", Category::Text)
            }
        }
        MYSQL_TYPE_STRING => {
            if bin {
                ("binary", Category::Binary)
            } else {
                ("char", Category::Text)
            }
        }
        MYSQL_TYPE_VARCHAR | MYSQL_TYPE_VAR_STRING => {
            if bin {
                ("varbinary", Category::Binary)
            } else {
                ("varchar", Category::Text)
            }
        }
        _ => ("", Category::Text),
    };
    let unsigned = f.contains(ColumnFlags::UNSIGNED_FLAG) && category == Category::Number && name != "year";
    Column { name: c.name_str().into_owned(), type_name: if unsigned { format!("{name} unsigned") } else { name.into() }, category }
}

fn cell(v: Value, binary: bool) -> Cell {
    let frac = |us: u32| if us == 0 { String::new() } else { format!(".{us:06}") };
    match v {
        Value::NULL => Cell::Null,
        Value::Bytes(b) if binary => Cell::Bytes(b),
        Value::Bytes(b) => Cell::Text(String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())),
        Value::Int(i) => Cell::Text(i.to_string()),
        Value::UInt(i) => Cell::Text(i.to_string()),
        Value::Float(f) => Cell::Text(f.to_string()),
        Value::Double(f) => Cell::Text(f.to_string()),
        Value::Date(y, m, d, 0, 0, 0, 0) => Cell::Text(format!("{y:04}-{m:02}-{d:02}")),
        Value::Date(y, m, d, h, mi, s, us) => Cell::Text(format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02}{}", frac(us))),
        Value::Time(neg, d, h, m, s, us) => {
            Cell::Text(format!("{}{:02}:{m:02}:{s:02}{}", if neg { "-" } else { "" }, d * 24 + u32::from(h), frac(us)))
        }
    }
}

fn values(params: &[Param]) -> mysql_async::Params {
    if params.is_empty() {
        return mysql_async::Params::Empty;
    }
    mysql_async::Params::Positional(
        params
            .iter()
            .map(|p| match p {
                Param::Null => Value::NULL,
                Param::Text(s) => Value::Bytes(s.clone().into_bytes()),
                Param::Bytes(b) => Value::Bytes(b.clone()),
            })
            .collect(),
    )
}

/// Both protocols return the same kind of result, but have different types.
macro_rules! rows {
    ($self:ident, $sql:expr, $params:expr, |$r:ident| $body:expr) => {
        if $params.is_empty() {
            let mut $r = $self.conn.query_iter($sql).await.map_err(error)?;
            $body
        } else {
            let mut $r = $self.conn.exec_iter($sql, values($params)).await.map_err(error)?;
            $body
        }
    };
}

impl MysqlSession {
    pub async fn connect(t: &Target) -> Result<Self> {
        let p = &t.profile;
        let limit = Duration::from_secs(p.connect_timeout_secs);
        let open = |encrypted| async move {
            let opts = options(t, encrypted)?;
            tokio::time::timeout(limit, Conn::new(opts))
                .await
                .map_err(|_| Error::new(Kind::Timeout, format!("{} did not answer within {} seconds.", p.target(), limit.as_secs())))?
                .map_err(|e| {
                    let e = error(e);
                    if e.kind == Kind::ConnectionLost {
                        Error::new(Kind::Network, format!("Could not reach {}: {}", p.target(), e.message))
                    } else {
                        e
                    }
                })
        };
        let encrypted = p.tls.mode != TlsMode::Disable && p.socket.is_none();
        let mut conn = match open(encrypted).await {
            Err(e) if encrypted && p.tls.mode == TlsMode::Prefer && e.kind == Kind::Tls => open(false).await?,
            Err(e) if e.kind == Kind::Auth && t.password.is_none() => {
                return Err(Error::new(Kind::NeedsSecret, format!("Enter the password for {}.", p.username))
                    .data(serde_json::json!({"secret": "password"})));
            }
            other => other?,
        };
        if p.read_only {
            conn.query_drop("SET SESSION TRANSACTION READ ONLY").await.map_err(error)?;
        }
        let cancel = Arc::new(Kill { opts: conn.opts().clone(), id: conn.id() });
        Ok(Self { conn, cancel })
    }

    fn in_tx(&self) -> bool {
        self.conn.last_ok_packet().is_some_and(|o| o.status_flags().contains(StatusFlags::SERVER_STATUS_IN_TRANS))
    }
}

#[async_trait]
impl Session for MysqlSession {
    fn canceller(&self) -> Arc<dyn Cancel> {
        self.cancel.clone()
    }
    fn is_closed(&self) -> bool {
        self.conn.is_disconnected()
    }

    async fn run(&mut self, text: &str, limit: usize) -> Result<RunOutput> {
        let st = sql::split(Engine::Mysql, text).into_iter().next().ok_or_else(|| Error::invalid("There is no statement to run."))?;
        // The server stops after the wanted rows. Stored programs and subqueries are not affected.
        let limited = st.class == sql::Class::Read && matches!(st.verb.as_str(), "SELECT" | "WITH" | "TABLE" | "VALUES");
        if limited {
            self.conn.query_drop(format!("SET SESSION sql_select_limit = {}", limit + 1)).await.map_err(error)?;
        }
        let result = async {
            let mut out = RunOutput::default();
            let mut r = self.conn.query_iter(text).await.map_err(error)?;
            let cols = r.columns().unwrap_or_default();
            out.columns = cols.iter().map(column).collect();
            let binary: Vec<bool> = cols.iter().map(is_binary).collect();
            let mut bytes = 0;
            while let Some(row) = r.next().await.map_err(error)? {
                if out.rows.len() >= limit || bytes > MAX_RESULT_BYTES {
                    out.truncated = true;
                    continue;
                }
                let row: Row = row.unwrap().into_iter().zip(&binary).map(|(v, b)| cell(v, *b)).collect();
                bytes += row.iter().map(Cell::size).sum::<usize>();
                out.rows.push(row);
            }
            if cols.is_empty() {
                out.affected = Some(r.affected_rows());
            }
            let mut more = 0;
            while !r.is_empty() {
                more += usize::from(!r.columns_ref().is_empty());
                r.for_each(drop).await.map_err(error)?;
            }
            drop(r);
            if more > 0 {
                out.notices.push(Notice {
                    severity: "INFO".into(),
                    message: format!("The statement returned {more} more result sets. Only the first one is shown."),
                });
            }
            Ok::<_, Error>(out)
        }
        .await;
        let warnings = self.conn.get_warnings();
        if limited && !self.conn.is_disconnected() {
            self.conn.query_drop("SET SESSION sql_select_limit = DEFAULT").await.map_err(error)?;
        }
        let mut out = result?;
        if warnings > 0 && !limited {
            let list: Vec<(String, u32, String)> = self.conn.query("SHOW WARNINGS LIMIT 50").await.map_err(error)?;
            out.notices.extend(list.into_iter().map(|w| Notice { severity: w.0.to_uppercase(), message: format!("{} ({})", w.2, w.1) }));
        }
        Ok(out)
    }

    async fn fetch(&mut self, sql: &str, params: &[Param]) -> Result<Vec<Row>> {
        rows!(self, sql, params, |r| {
            let binary: Vec<bool> = r.columns_ref().iter().map(is_binary).collect();
            let mut out = Vec::new();
            while let Some(row) = r.next().await.map_err(error)? {
                out.push(row.unwrap().into_iter().zip(&binary).map(|(v, b)| cell(v, *b)).collect());
            }
            r.drop_result().await.map_err(error)?;
            Ok(out)
        })
    }

    async fn exec(&mut self, sql: &str, params: &[Param]) -> Result<u64> {
        rows!(self, sql, params, |r| {
            let n = r.affected_rows();
            r.for_each(drop).await.map_err(error)?;
            r.drop_result().await.map_err(error)?;
            Ok(n)
        })
    }

    async fn stream(&mut self, sql: &str, params: &[Param], out: ChunkSender) -> Result<()> {
        rows!(self, sql, params, |r| {
            let binary: Vec<bool> = r.columns_ref().iter().map(is_binary).collect();
            let mut open = out.send(Chunk::Columns(r.columns_ref().iter().map(column).collect())).await.is_ok();
            let mut chunk = Vec::with_capacity(500);
            while let Some(row) = r.next().await.map_err(error)? {
                if !open {
                    continue;
                }
                chunk.push(row.unwrap().into_iter().zip(&binary).map(|(v, b)| cell(v, *b)).collect());
                if chunk.len() == 500 {
                    open = out.send(Chunk::Rows(std::mem::take(&mut chunk))).await.is_ok();
                    if !open {
                        let _ = self.cancel.cancel().await;
                    }
                }
            }
            if open {
                let _ = out.send(Chunk::Rows(chunk)).await;
            }
            r.drop_result().await.map_err(error)?;
            Ok(())
        })
    }

    async fn tx_state(&mut self) -> Result<TxState> {
        self.conn.ping().await.map_err(error)?;
        Ok(if self.in_tx() { TxState::Active } else { TxState::None })
    }
}
