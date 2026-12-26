//! Import, export, scripts, backup and restore. Paths come from a file dialog.

use crate::{
    state::{App, St},
    store::BackupItem,
};
use bakudb_core::{
    adapter,
    backup::{self, BackupDone, BackupOptions, Inspection, RestoreOptions, Restored, Tool},
    data::{self, Browse},
    error::{Error, Kind, Result},
    export::{self, ExportOptions, Exported},
    import::{self, ImportOptions, Imported, Preview, Source},
    manager::now_ms,
    model::*,
    script::{self, ScriptOptions, ScriptReport},
    sql::{self, Class},
};
use serde::Deserialize;
use std::{sync::Arc, time::Instant};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum What {
    /// The filtered rows of a table
    Table { browse: Browse },
    /// The result of a query, which runs again
    Query { sql: String, schema: Option<String> },
}

#[tauri::command]
pub async fn export_run(
    app: St<'_>,
    id: String,
    database: String,
    what: What,
    options: ExportOptions,
    path: String,
    job: String,
) -> Result<Exported> {
    let path = app.granted(&path)?;
    let mut u = app.using(&id, &database).await?.exclusive();
    let running = app.job(&job);
    let e = u.db.engine;
    let done = match what {
        What::Table { browse } => {
            let a = u.db.adapter.clone();
            let t = adapter::table(&*a, &mut **u, &browse.schema, &browse.table).await?;
            let (sql, params, _) = data::select_all(e, &t, &browse)?;
            export::query(&running.job, e, &mut **u, &sql, &params, &options, &path).await?
        }
        What::Query { sql: text, schema } => {
            let list = sql::split(e, &text);
            let [st] = list.as_slice() else { return Err(Error::invalid("Select exactly one query to export.")) };
            // It would run a second time.
            if st.class != Class::Read {
                return Err(Error::unsupported("Only queries that read data can be exported, because the export runs them again."));
            }
            if let Some(s) = schema.filter(|s| !s.is_empty()) {
                let q = sql::ident(e, &s);
                match e {
                    Engine::Postgres => drop(u.exec(&format!("SET search_path TO {q}, public"), &[]).await?),
                    e if e.is_mysql() => drop(u.run(&format!("USE {q}"), 0).await?),
                    _ => {}
                }
            }
            return export::query(&running.job, e, &mut **u, &st.text, &[], &options, &path).await;
        }
    };
    u.finish();
    Ok(done)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedColumn {
    name: String,
    type_name: String,
    category: Category,
}

/// Rows that are on screen, for example the selected ones
#[tauri::command]
pub async fn export_rows(
    app: St<'_>,
    engine: Engine,
    columns: Vec<LoadedColumn>,
    rows: Vec<Vec<Option<String>>>,
    options: ExportOptions,
    path: String,
) -> Result<Exported> {
    let path = app.granted(&path)?;
    let cols: Vec<Column> = columns.into_iter().map(|c| Column { name: c.name, type_name: c.type_name, category: c.category }).collect();
    let binary: Vec<bool> = cols.iter().map(|c| c.category == Category::Binary).collect();
    let cell = |(v, bin): (Option<String>, &bool)| match v {
        None => Cell::Null,
        Some(v) if *bin => unhex(&v).map_or(Cell::Text(v), Cell::Bytes),
        Some(v) => Cell::Text(v),
    };
    let rows = rows.into_iter().map(|r| r.into_iter().zip(&binary).map(cell).collect()).collect();
    export::rows(engine, cols, rows, &options, &path).await
}

#[tauri::command]
pub async fn import_preview(app: St<'_>, source: Source) -> Result<Preview> {
    app.granted(&source.path)?;
    import::preview(source).await
}

/// Problems per row and mapped column. The database has the last word.
#[tauri::command]
pub async fn import_check(
    app: St<'_>,
    id: String,
    database: String,
    schema: String,
    table: String,
    rows: Vec<Vec<Option<String>>>,
    mapping: Vec<import::Mapping>,
) -> Result<Vec<(usize, String, String)>> {
    let mut u = app.using(&id, &database).await?;
    let a = u.db.adapter.clone();
    let t = adapter::table(&*a, &mut **u, &schema, &table).await?;
    let mut out = Vec::new();
    for c in &t.columns {
        let from = mapping.iter().find(|m| m.column == c.name).map(|m| m.source);
        let missing = import::problem(None, c);
        if from.is_none()
            && let Some(p) = missing
        {
            out.push((0, c.name.clone(), p));
            continue;
        }
        let Some(from) = from else { continue };
        for (n, r) in rows.iter().enumerate() {
            if let Some(p) = import::problem(r.get(from).and_then(Option::as_deref), c) {
                out.push((n + 1, c.name.clone(), p));
            }
        }
    }
    Ok(out)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn import_run(
    app: St<'_>,
    id: String,
    database: String,
    schema: String,
    table: String,
    source: Source,
    options: ImportOptions,
    job: String,
) -> Result<Imported> {
    app.granted(&source.path)?;
    let mut u = app.using(&id, &database).await?.exclusive();
    u.writable()?;
    let running = app.job(&job);
    let (a, e) = (u.db.adapter.clone(), u.db.engine);
    let t = adapter::table(&*a, &mut **u, &schema, &table).await?;
    import::run(&running.job, e, &mut **u, &t, source, &options).await
}

/// Runs an SQL file of any size.
#[tauri::command]
pub async fn script_run(
    app: St<'_>,
    id: String,
    database: String,
    path: String,
    options: ScriptOptions,
    job: String,
) -> Result<ScriptReport> {
    let path = app.granted(&path)?;
    let mut u = app.using(&id, &database).await?.exclusive();
    u.writable()?;
    let running = app.job(&job);
    let e = u.db.engine;
    script::run_file(&running.job, e, &mut **u, &path, &options).await
}

// ---- backup ----

fn tool_dir(app: &App, e: Engine) -> Option<String> {
    let s = app.settings();
    Some(if e == Engine::Postgres { s.postgres_tools } else { s.mysql_tools }).filter(|d| !d.trim().is_empty())
}

#[tauri::command]
pub async fn backup_tools(app: St<'_>, engine: Engine) -> Result<Vec<Tool>> {
    Ok(backup::tools_for(engine, tool_dir(&app, engine).as_deref()).await)
}

#[tauri::command]
pub async fn backups_list(app: St<'_>) -> Result<Vec<BackupItem>> {
    app.store.backups()
}

/// Forgets an entry. The file itself stays.
#[tauri::command]
pub async fn backup_forget(app: St<'_>, entry: i64) -> Result<()> {
    app.store.delete_backup_entry(entry)
}

fn record(app: &Arc<App>, mut b: BackupItem, start: Instant, error: Option<&Error>) {
    b.duration_ms = start.elapsed().as_millis() as i64;
    if let Some(e) = error {
        b.status = if e.kind == Kind::Cancelled { "cancelled" } else { "failed" }.into();
        b.message = Some(e.message.clone());
    }
    if let Err(e) = app.store.add_backup(&b) {
        log::warn!("The backup history could not be written: {}", e.message);
    }
}

async fn destination(app: &St<'_>, id: &str, database: &str) -> Result<(Engine, String, adapter::Target)> {
    let open = app.sql.get(id)?;
    let mut t = open.target().await?;
    if !database.is_empty() && open.info.engine != Engine::Sqlite {
        t.profile.database = database.into();
    }
    Ok((open.info.engine, open.info.version.clone(), t))
}

#[tauri::command]
pub async fn backup_run(
    app: St<'_>,
    id: String,
    database: String,
    mut options: BackupOptions,
    path: String,
    job: String,
) -> Result<BackupDone> {
    let file = app.granted(&path)?;
    let (e, version, t) = destination(&app, &id, &database).await?;
    options.tool_dir = tool_dir(&app, e);
    let running = app.job(&job);
    let start = Instant::now();
    let content = serde_json::to_value(options.content)?.as_str().unwrap_or("").to_string();
    let item = BackupItem {
        profile_id: Some(id),
        profile_name: t.profile.name.clone(),
        database: if e == Engine::Sqlite { t.profile.file.clone() } else { t.profile.database.clone() },
        kind: "backup".into(),
        format: options.format.clone(),
        content,
        path,
        started_at: now_ms() as i64,
        status: "done".into(),
        ..Default::default()
    };
    let r = backup::backup(&running.job, e, &t, &version, &options, &file).await;
    let item = match &r {
        Ok(d) => BackupItem { bytes: Some(d.bytes as i64), tool: Some(d.tool.clone()), ..item },
        Err(_) => item,
    };
    record(&app, item, start, r.as_ref().err());
    r
}

/// A file of the backup history can be used again without the file dialog.
#[tauri::command]
pub async fn backup_reopen(app: St<'_>, entry: i64) -> Result<String> {
    let b = app
        .store
        .backups()?
        .into_iter()
        .find(|b| b.id == entry && b.kind == "backup")
        .ok_or_else(|| Error::new(Kind::NotFound, "This backup is not in the history any more."))?;
    if !b.exists {
        return Err(Error::new(Kind::NotFound, format!("{} does not exist any more.", b.path)));
    }
    Ok(app.grant(b.path.into()))
}

#[tauri::command]
pub async fn backup_inspect(app: St<'_>, path: String) -> Result<Inspection> {
    let p = app.granted(&path)?;
    backup::inspect(&p, tool_dir(&app, Engine::Postgres).as_deref()).await
}

/// What a restore would change: the destination, and how many tables it already has
#[tauri::command]
pub async fn restore_target(app: St<'_>, id: String, database: String) -> Result<(String, usize)> {
    let mut u = app.using(&id, &database).await?;
    let e = u.db.engine;
    // One MySQL database is one schema.
    let only = e.is_mysql().then_some(database.as_str());
    let n = backup::occupied(e, &mut **u, only).await?;
    Ok((restore_name(e, &u.open.profile, &database), n))
}

fn restore_name(e: Engine, p: &bakudb_core::config::Profile, database: &str) -> String {
    match e {
        Engine::Sqlite => p.target(),
        _ if database.is_empty() => p.database.clone(),
        _ => database.into(),
    }
}

/// `confirm` is the name of the destination as the user typed it.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn restore_run(
    app: St<'_>,
    id: String,
    database: String,
    format: String,
    path: String,
    mut options: RestoreOptions,
    confirm: String,
    job: String,
) -> Result<Restored> {
    let file = app.granted(&path)?;
    let (e, version, t) = destination(&app, &id, &database).await?;
    let name = restore_name(e, &t.profile, &database);
    if confirm.trim() != name || name.is_empty() {
        return Err(Error::invalid(format!("Type “{name}” to confirm the destination.")));
    }
    options.tool_dir = tool_dir(&app, e);
    let running = app.job(&job);
    let start = Instant::now();
    let item = BackupItem {
        profile_id: Some(id),
        profile_name: t.profile.name.clone(),
        database: name,
        kind: "restore".into(),
        format: format.clone(),
        content: serde_json::to_value(options.content)?.as_str().unwrap_or("").into(),
        path,
        started_at: now_ms() as i64,
        ..Default::default()
    };
    let r = backup::restore(&running.job, e, &t, &version, &format, &file, &options).await;
    let status = match &r {
        Ok(d) if d.errors.is_empty() => "done",
        Ok(d) if d.partial => "partial",
        _ => "failed",
    };
    let message = r.as_ref().ok().and_then(|d| d.errors.first().cloned());
    record(&app, BackupItem { status: status.into(), message, ..item }, start, r.as_ref().err());
    r
}
