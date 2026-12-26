//! The Redis and MongoDB workspaces

use crate::state::St;
use bakudb_core::{
    error::Result,
    mongo::{Changed, CollectionInfo, DbInfo, Docs, Find, MongoChange},
    redis_db::{Bin, Change, CommandCheck, KeyValue, RedisInfo, Scan},
};

#[tauri::command]
pub async fn redis_info(app: St<'_>, id: String) -> Result<RedisInfo> {
    app.redis(&id)?.info().await
}

/// The complete answer of INFO
#[tauri::command]
pub async fn redis_server(app: St<'_>, id: String) -> Result<String> {
    app.redis(&id)?.info_text().await
}

#[tauri::command]
pub async fn redis_scan(app: St<'_>, id: String, db: i64, pattern: String, kind: String, cursor: String, count: usize) -> Result<Scan> {
    app.redis(&id)?.scan(db, &pattern, &kind, &cursor, count).await
}

#[tauri::command]
pub async fn redis_get(app: St<'_>, id: String, db: i64, key: Bin, next: Option<String>, count: usize) -> Result<KeyValue> {
    app.redis(&id)?.get(db, &key, next.as_deref(), count).await
}

#[tauri::command]
pub async fn redis_change(app: St<'_>, id: String, db: i64, key: Bin, change: Change) -> Result<()> {
    app.redis(&id)?.change(db, &key, &change).await
}

#[tauri::command]
pub async fn redis_check(app: St<'_>, id: String, line: String) -> Result<CommandCheck> {
    app.redis(&id)?.check(&line).await
}

#[tauri::command]
pub async fn redis_command(app: St<'_>, id: String, db: i64, line: String) -> Result<String> {
    app.redis(&id)?.command(db, &line).await
}

#[tauri::command]
pub async fn mongo_databases(app: St<'_>, id: String) -> Result<Vec<DbInfo>> {
    app.mongo(&id)?.databases().await
}

#[tauri::command]
pub async fn mongo_collections(app: St<'_>, id: String, db: String) -> Result<Vec<CollectionInfo>> {
    app.mongo(&id)?.collections(&db).await
}

#[tauri::command]
pub async fn mongo_stats(app: St<'_>, id: String, db: String, collection: String) -> Result<Vec<(String, Option<i64>)>> {
    app.mongo(&id)?.stats(&db, &collection).await
}

#[tauri::command]
pub async fn mongo_find(app: St<'_>, id: String, db: String, collection: String, find: Find, op: String) -> Result<Docs> {
    app.mongo(&id)?.find(&db, &collection, &find, &op).await
}

#[tauri::command]
pub async fn mongo_count(app: St<'_>, id: String, db: String, collection: String, filter: String, op: String) -> Result<u64> {
    app.mongo(&id)?.count(&db, &collection, &filter, &op).await
}

#[tauri::command]
pub async fn mongo_aggregate(
    app: St<'_>,
    id: String,
    db: String,
    collection: String,
    pipeline: String,
    limit: usize,
    op: String,
) -> Result<Docs> {
    app.mongo(&id)?.aggregate(&db, &collection, &pipeline, limit, &op).await
}

#[tauri::command]
pub async fn mongo_explain(
    app: St<'_>,
    id: String,
    db: String,
    collection: String,
    find: Find,
    pipeline: Option<String>,
    measured: bool,
) -> Result<String> {
    app.mongo(&id)?.explain(&db, &collection, &find, pipeline.as_deref(), measured).await
}

#[tauri::command]
pub async fn mongo_indexes(app: St<'_>, id: String, db: String, collection: String) -> Result<Vec<String>> {
    app.mongo(&id)?.indexes(&db, &collection).await
}

#[tauri::command]
pub async fn mongo_change(app: St<'_>, id: String, db: String, collection: String, change: MongoChange) -> Result<Changed> {
    app.mongo(&id)?.change(&db, &collection, &change).await
}

#[tauri::command]
pub async fn mongo_command(app: St<'_>, id: String, db: String, command: String) -> Result<String> {
    app.mongo(&id)?.console(&db, &command).await
}

#[tauri::command]
pub async fn mongo_cancel(app: St<'_>, id: String, op: String) -> Result<()> {
    app.mongo(&id)?.cancel(&op).await
}
