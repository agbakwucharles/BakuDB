//! MySQL 8 and MariaDB. Both speak one protocol, but differ in their system tables.

mod introspect;
mod session;

pub use session::MysqlSession;

use crate::{adapter::*, error::Result, model::*};
use async_trait::async_trait;

pub struct Mysql(pub Engine);

#[async_trait]
impl Adapter for Mysql {
    fn engine(&self) -> Engine {
        self.0
    }
    async fn connect(&self, target: &Target) -> Result<Box<dyn Session>> {
        Ok(Box::new(MysqlSession::connect(target).await?))
    }
    async fn info(&self, s: &mut dyn Session) -> Result<ServerInfo> {
        introspect::info(s).await
    }
    async fn schemas(&self, s: &mut dyn Session) -> Result<Vec<SchemaInfo>> {
        introspect::schemas(s).await
    }
    async fn objects(&self, s: &mut dyn Session, schema: &str, kind: ObjectKind) -> Result<Vec<ObjectInfo>> {
        introspect::objects(s, Some(schema), kind, "", 100_000).await
    }
    async fn search(&self, s: &mut dyn Session, text: &str, limit: usize) -> Result<Vec<ObjectInfo>> {
        use ObjectKind::*;
        let mut out = Vec::new();
        for kind in [Table, View, Function, Procedure, Trigger, Index] {
            out.extend(introspect::objects(s, None, kind, text, limit).await?);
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
