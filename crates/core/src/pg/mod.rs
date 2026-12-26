//! PostgreSQL 14 and later. Older servers may work, but are not tested.

pub mod admin;
pub(crate) mod introspect;
mod plan;
pub mod roles;
mod session;

pub use session::{PgSession, category};

use crate::{adapter::*, error::Result, model::*};
use async_trait::async_trait;

pub struct Postgres;

#[async_trait]
impl Adapter for Postgres {
    fn engine(&self) -> Engine {
        Engine::Postgres
    }
    async fn connect(&self, target: &Target) -> Result<Box<dyn Session>> {
        Ok(Box::new(PgSession::connect(target).await?))
    }
    async fn info(&self, s: &mut dyn Session) -> Result<ServerInfo> {
        introspect::info(s).await
    }
    async fn databases(&self, s: &mut dyn Session) -> Result<Vec<String>> {
        introspect::databases(s).await
    }
    async fn schemas(&self, s: &mut dyn Session) -> Result<Vec<SchemaInfo>> {
        introspect::schemas(s).await
    }
    async fn objects(&self, s: &mut dyn Session, schema: &str, kind: ObjectKind) -> Result<Vec<ObjectInfo>> {
        introspect::objects(s, schema, kind).await
    }
    async fn search(&self, s: &mut dyn Session, text: &str, limit: usize) -> Result<Vec<ObjectInfo>> {
        introspect::search(s, text, limit).await
    }
    async fn tables(&self, s: &mut dyn Session, schema: &str, only: Option<&str>) -> Result<Vec<TableDetail>> {
        introspect::tables(s, schema, only).await
    }
    async fn definition(&self, s: &mut dyn Session, o: &ObjectInfo) -> Result<String> {
        introspect::definition(s, o).await
    }
    async fn explain(&self, s: &mut dyn Session, sql: &str, analyze: bool) -> Result<Plan> {
        plan::explain(s, sql, analyze).await
    }
    async fn metrics(&self, s: &mut dyn Session) -> Result<Vec<Metric>> {
        admin::metrics(s).await
    }
    async fn report(&self, s: &mut dyn Session, name: &str) -> Result<Grid> {
        admin::report(s, name).await
    }
}
