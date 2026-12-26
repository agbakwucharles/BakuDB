//! The editor, query history, and the rows of tables

use crate::{
    logging::redact_sql,
    state::St,
    store::{HistoryItem, SavedQuery},
};
use bakudb_core::{
    adapter,
    data::{self, Applied, Browse, Edit, Page, RowChange},
    error::Result,
    manager::{RunRequest, ScriptResult, now_ms},
    model::*,
    sql::{self, Statement},
};
use std::{collections::BTreeMap, time::Instant};

/// Statements with their position, parameters and warnings
#[tauri::command]
pub async fn sql_split(engine: Engine, sql: String) -> Result<Vec<Statement>> {
    Ok(sql::split(engine, &sql))
}

#[tauri::command]
pub async fn sql_run(app: St<'_>, id: String, request: RunRequest, private: bool) -> Result<ScriptResult> {
    let open = app.sql.get(&id)?;
    let s = app.settings();
    let start = Instant::now();
    let keep = s.history_enabled && !private;
    let mut item = HistoryItem {
        profile_id: Some(id),
        database: request.database.clone(),
        sql: if keep { redact_sql(open.info.engine, request.sql.trim()).chars().take(100_000).collect() } else { String::new() },
        ran_at: now_ms() as i64,
        ..Default::default()
    };
    let result = open.run(request).await;
    if keep {
        item.duration_ms = start.elapsed().as_secs_f64() * 1000.0;
        match &result {
            Ok(r) => {
                let out = r.results.iter().rev().find_map(|r| r.output.as_ref());
                item.rows = out.filter(|o| !o.columns.is_empty()).map(|o| o.rows.len() as i64);
                item.affected = out.and_then(|o| o.affected).map(|n| n as i64);
                item.error = r.results.iter().find_map(|r| r.error.as_ref()).map(|e| e.message.clone());
            }
            Err(e) => item.error = Some(e.message.clone()),
        }
        if let Err(e) = app.store.add_history(&item) {
            log::warn!("The query history could not be written: {}", e.message);
        }
    }
    result
}

#[tauri::command]
pub async fn sql_cancel(app: St<'_>, id: String, tab: String) -> Result<()> {
    app.sql.get(&id)?.cancel_tab(&tab).await
}

/// Ends the session of an editor tab. What was not committed is rolled back.
#[tauri::command]
pub async fn tab_close(app: St<'_>, id: String, tab: String) -> Result<()> {
    if let Ok(o) = app.sql.get(&id) {
        let _ = o.cancel_tab(&tab).await;
        o.close_tab(&tab);
    }
    Ok(())
}

#[tauri::command]
pub async fn explain_run(
    app: St<'_>,
    id: String,
    database: String,
    schema: Option<String>,
    sql: String,
    analyze: bool,
    op: String,
) -> Result<Plan> {
    let mut u = app.using(&id, &database).await?.exclusive();
    let (a, e, secs, cancel) = (u.db.adapter.clone(), u.db.engine, u.open.profile.query_timeout_secs, u.canceller());
    if let Some(s) = schema.filter(|s| !s.is_empty()) {
        let q = sql::ident(e, &s);
        match e {
            Engine::Postgres => drop(u.exec(&format!("SET search_path TO {q}, public"), &[]).await?),
            e if e.is_mysql() => drop(u.run(&format!("USE {q}"), 0).await?),
            _ => {}
        }
    }
    app.limited(Some(&op), secs, cancel, a.explain(&mut **u, &sql, analyze)).await
}

#[tauri::command]
pub async fn history_list(
    app: St<'_>,
    profile: Option<String>,
    text: String,
    before: Option<i64>,
    limit: usize,
) -> Result<Vec<HistoryItem>> {
    app.store.history(profile.as_deref(), &text, before, limit)
}

/// Without a number the whole history is deleted.
#[tauri::command]
pub async fn history_delete(app: St<'_>, entry: Option<i64>) -> Result<()> {
    app.store.delete_history(entry)
}

#[tauri::command]
pub async fn saved_list(app: St<'_>) -> Result<Vec<SavedQuery>> {
    app.store.saved_queries()
}

#[tauri::command]
pub async fn saved_save(app: St<'_>, mut query: SavedQuery) -> Result<SavedQuery> {
    if query.id.is_empty() {
        query.id = uuid::Uuid::new_v4().to_string();
    }
    app.store.save_query(&query)?;
    Ok(query)
}

#[tauri::command]
pub async fn saved_delete(app: St<'_>, query: String) -> Result<()> {
    app.store.delete_query(&query)
}

// ---- rows of a table ----

#[tauri::command]
pub async fn data_browse(app: St<'_>, id: String, database: String, browse: Browse, op: Option<String>) -> Result<Page> {
    let mut u = app.using(&id, &database).await?;
    let (a, e, secs, cancel) = (u.db.adapter.clone(), u.db.engine, u.open.profile.query_timeout_secs, u.canceller());
    let work = async {
        let t = adapter::table(&*a, &mut **u, &browse.schema, &browse.table).await?;
        data::browse(e, &mut **u, &t, &browse).await
    };
    app.limited(op.as_deref(), secs, cancel, work).await
}

#[tauri::command]
pub async fn data_count(app: St<'_>, id: String, database: String, browse: Browse, op: Option<String>) -> Result<i64> {
    let mut u = app.using(&id, &database).await?;
    let (a, e, secs, cancel) = (u.db.adapter.clone(), u.db.engine, u.open.profile.query_timeout_secs, u.canceller());
    let work = async {
        let t = adapter::table(&*a, &mut **u, &browse.schema, &browse.table).await?;
        data::count(e, &mut **u, &t, &browse).await
    };
    app.limited(op.as_deref(), secs, cancel, work).await
}

/// One complete value, for a cell that was shortened
#[tauri::command]
pub async fn data_value(
    app: St<'_>,
    id: String,
    database: String,
    schema: String,
    table: String,
    key: BTreeMap<String, Edit>,
    column: String,
) -> Result<serde_json::Value> {
    let mut u = app.using(&id, &database).await?;
    let (a, e) = (u.db.adapter.clone(), u.db.engine);
    let t = adapter::table(&*a, &mut **u, &schema, &table).await?;
    Ok(data::value(e, &mut **u, &t, &key, &column).await?.full())
}

#[tauri::command]
pub async fn data_preview(
    app: St<'_>,
    id: String,
    database: String,
    schema: String,
    table: String,
    changes: Vec<RowChange>,
) -> Result<String> {
    let mut u = app.using(&id, &database).await?;
    let (a, e) = (u.db.adapter.clone(), u.db.engine);
    let t = adapter::table(&*a, &mut **u, &schema, &table).await?;
    data::preview(e, &t, &changes)
}

/// Applies all changes in one transaction, or none of them.
#[tauri::command]
pub async fn data_apply(
    app: St<'_>,
    id: String,
    database: String,
    schema: String,
    table: String,
    changes: Vec<RowChange>,
    op: Option<String>,
) -> Result<Applied> {
    let mut u = app.using(&id, &database).await?.exclusive();
    u.writable()?;
    let (a, e, secs, cancel) = (u.db.adapter.clone(), u.db.engine, u.open.profile.query_timeout_secs, u.canceller());
    let work = async {
        let t = adapter::table(&*a, &mut **u, &schema, &table).await?;
        data::apply(e, &mut **u, &t, &changes).await
    };
    let r = app.limited(op.as_deref(), secs, cancel, work).await?;
    u.finish();
    Ok(r)
}
