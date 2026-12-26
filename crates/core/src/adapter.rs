//! The interface every SQL engine implements. Redis and MongoDB have workspaces of their own instead,
//! because a relational interface would misrepresent them.

use crate::{
    config::{Profile, Secret},
    error::{Error, Result},
    model::*,
    ssh::Tunnel,
};
use async_trait::async_trait;
use std::sync::Arc;
use tokio::sync::mpsc;

/// Everything needed to open a connection.
#[derive(Clone)]
pub struct Target {
    pub profile: Profile,
    pub password: Option<Secret>,
    /// Kept here so the tunnel lives as long as its connections.
    pub tunnel: Option<Arc<Tunnel>>,
}

impl Target {
    /// Where to dial. With a tunnel this is the local end, while TLS still checks the real host name.
    pub fn address(&self) -> (&str, u16) {
        match &self.tunnel {
            Some(t) => ("127.0.0.1", t.port),
            None => (&self.profile.host, self.profile.port),
        }
    }
}

/// A bound value of a generated statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Param {
    Null,
    Text(String),
    Bytes(Vec<u8>),
}
impl From<&str> for Param {
    fn from(s: &str) -> Self {
        Self::Text(s.into())
    }
}
impl From<Option<&str>> for Param {
    fn from(s: Option<&str>) -> Self {
        s.map_or(Self::Null, Into::into)
    }
}

/// Interrupts whatever a session is running. It works while the session is borrowed.
#[async_trait]
pub trait Cancel: Send + Sync {
    async fn cancel(&self) -> Result<()>;
}

/// Rows on their way to a file. The channel is bounded, so a slow disk slows the query down.
pub enum Chunk {
    Columns(Vec<Column>),
    Rows(Vec<Row>),
}
pub type ChunkSender = mpsc::Sender<Chunk>;

/// One physical connection. A transaction belongs to the session that began it.
#[async_trait]
pub trait Session: Send {
    fn canceller(&self) -> Arc<dyn Cancel>;
    fn is_closed(&self) -> bool;
    /// Runs one statement written by the user and keeps at most `limit` rows.
    async fn run(&mut self, sql: &str, limit: usize) -> Result<RunOutput>;
    /// Runs a generated query with bound values. Only for results of known, small size.
    async fn fetch(&mut self, sql: &str, params: &[Param]) -> Result<Vec<Row>>;
    /// Runs a generated statement and returns the number of rows it matched.
    async fn exec(&mut self, sql: &str, params: &[Param]) -> Result<u64>;
    /// Sends every row through the channel. It ends early if the receiver is gone.
    async fn stream(&mut self, sql: &str, params: &[Param], out: ChunkSender) -> Result<()>;
    async fn tx_state(&mut self) -> Result<TxState>;
    /// COPY needs more than statements and rows.
    fn as_postgres(&mut self) -> Option<&mut crate::pg::PgSession> {
        None
    }
}

/// Metadata and administration of one engine. Methods with a default body are optional.
#[async_trait]
pub trait Adapter: Send + Sync {
    fn engine(&self) -> Engine;
    async fn connect(&self, target: &Target) -> Result<Box<dyn Session>>;
    async fn info(&self, s: &mut dyn Session) -> Result<ServerInfo>;
    /// Databases that need a connection of their own
    async fn databases(&self, _: &mut dyn Session) -> Result<Vec<String>> {
        Ok(vec![])
    }
    async fn schemas(&self, s: &mut dyn Session) -> Result<Vec<SchemaInfo>>;
    async fn objects(&self, s: &mut dyn Session, schema: &str, kind: ObjectKind) -> Result<Vec<ObjectInfo>>;
    /// Objects of all visible schemas whose name contains the text
    async fn search(&self, s: &mut dyn Session, text: &str, limit: usize) -> Result<Vec<ObjectInfo>>;
    /// All relations of a schema, or only the named one
    async fn tables(&self, s: &mut dyn Session, schema: &str, only: Option<&str>) -> Result<Vec<TableDetail>>;
    /// The statement that would create the object
    async fn definition(&self, s: &mut dyn Session, o: &ObjectInfo) -> Result<String>;
    async fn explain(&self, _: &mut dyn Session, _sql: &str, _analyze: bool) -> Result<Plan> {
        Err(Error::unsupported("This engine has no execution plans."))
    }
    async fn metrics(&self, _: &mut dyn Session) -> Result<Vec<Metric>> {
        Err(Error::unsupported("This engine offers no metrics."))
    }
    /// An administration list, such as `sessions`, `locks` or `sizes`
    async fn report(&self, _: &mut dyn Session, name: &str) -> Result<Grid> {
        Err(Error::unsupported(format!("{} has no “{name}” view.", self.engine().label())))
    }
}

pub fn for_engine(e: Engine) -> Result<Arc<dyn Adapter>> {
    Ok(match e {
        Engine::Postgres => Arc::new(crate::pg::Postgres),
        Engine::Sqlite => Arc::new(crate::sqlite::Sqlite),
        Engine::Mysql | Engine::Mariadb => Arc::new(crate::mysql::Mysql(e)),
        Engine::Redis | Engine::Mongodb => return Err(Error::unsupported(format!("{} is not an SQL database.", e.label()))),
    })
}

/// The one table, or a clear error
pub async fn table(a: &dyn Adapter, s: &mut dyn Session, schema: &str, name: &str) -> Result<TableDetail> {
    a.tables(s, schema, Some(name))
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| Error::new(crate::error::Kind::NotFound, format!("{schema}.{name} does not exist, or you may not see it.")))
}
