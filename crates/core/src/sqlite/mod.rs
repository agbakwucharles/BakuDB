//! SQLite database files. Each session is one connection on a thread of its own.

mod introspect;
mod session;

pub use session::{SqliteSession, category_of, error, open_plain};

use crate::{adapter::*, error::Result, model::*};
use async_trait::async_trait;

pub struct Sqlite;

#[async_trait]
impl Adapter for Sqlite {
    fn engine(&self) -> Engine {
        Engine::Sqlite
    }
    async fn connect(&self, target: &Target) -> Result<Box<dyn Session>> {
        Ok(Box::new(SqliteSession::connect(target).await?))
    }
    async fn info(&self, s: &mut dyn Session) -> Result<ServerInfo> {
        introspect::info(s).await
    }
    async fn schemas(&self, s: &mut dyn Session) -> Result<Vec<SchemaInfo>> {
        introspect::schemas(s).await
    }
    async fn objects(&self, s: &mut dyn Session, schema: &str, kind: ObjectKind) -> Result<Vec<ObjectInfo>> {
        introspect::objects(s, schema, kind, "").await
    }
    async fn search(&self, s: &mut dyn Session, text: &str, limit: usize) -> Result<Vec<ObjectInfo>> {
        let mut out = Vec::new();
        for schema in self.schemas(s).await? {
            for kind in [ObjectKind::Table, ObjectKind::View, ObjectKind::Index, ObjectKind::Trigger] {
                out.extend(introspect::objects(s, &schema.name, kind, text).await?);
            }
        }
        out.truncate(limit);
        Ok(out)
    }
    async fn tables(&self, s: &mut dyn Session, schema: &str, only: Option<&str>) -> Result<Vec<TableDetail>> {
        introspect::tables(s, schema, only).await
    }
    async fn definition(&self, s: &mut dyn Session, o: &ObjectInfo) -> Result<String> {
        introspect::definition(s, o).await
    }
    async fn explain(&self, s: &mut dyn Session, sql: &str, analyze: bool) -> Result<Plan> {
        introspect::explain(s, sql, analyze).await
    }
    async fn metrics(&self, s: &mut dyn Session) -> Result<Vec<Metric>> {
        introspect::metrics(s).await
    }
    async fn report(&self, s: &mut dyn Session, name: &str) -> Result<Grid> {
        introspect::report(s, name).await
    }
}
