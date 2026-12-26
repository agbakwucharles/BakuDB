//! Metadata, schema changes, administration, comparison and code generation

use crate::state::St;
use bakudb_core::{
    adapter,
    codegen::{self, Code},
    compare::{self, Migration, Snapshot},
    ddl::{self, Change, DdlDone, DdlPlan},
    error::{Error, Kind, Result},
    manager::now_ms,
    model::*,
    pg::{admin, roles},
};
use serde::{Deserialize, Serialize};

#[tauri::command]
pub async fn databases_list(app: St<'_>, id: String) -> Result<Vec<String>> {
    let mut u = app.using(&id, "").await?;
    let a = u.db.adapter.clone();
    a.databases(&mut **u).await
}

#[tauri::command]
pub async fn schemas_list(app: St<'_>, id: String, database: String) -> Result<Vec<SchemaInfo>> {
    let mut u = app.using(&id, &database).await?;
    let a = u.db.adapter.clone();
    a.schemas(&mut **u).await
}

#[tauri::command]
pub async fn objects_list(app: St<'_>, id: String, database: String, schema: String, kind: ObjectKind) -> Result<Vec<ObjectInfo>> {
    let mut u = app.using(&id, &database).await?;
    let a = u.db.adapter.clone();
    a.objects(&mut **u, &schema, kind).await
}

#[tauri::command]
pub async fn objects_search(app: St<'_>, id: String, database: String, text: String) -> Result<Vec<ObjectInfo>> {
    let mut u = app.using(&id, &database).await?;
    let a = u.db.adapter.clone();
    a.search(&mut **u, &text, 200).await
}

#[tauri::command]
pub async fn table_get(app: St<'_>, id: String, database: String, schema: String, name: String) -> Result<TableDetail> {
    let mut u = app.using(&id, &database).await?;
    let a = u.db.adapter.clone();
    adapter::table(&*a, &mut **u, &schema, &name).await
}

/// Every table and view of a schema, for diagrams and completion
#[tauri::command]
pub async fn tables_get(app: St<'_>, id: String, database: String, schema: String) -> Result<Vec<TableDetail>> {
    let mut u = app.using(&id, &database).await?;
    let a = u.db.adapter.clone();
    a.tables(&mut **u, &schema, None).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectRef {
    kind: ObjectKind,
    schema: String,
    name: String,
    id: Option<String>,
    detail: Option<String>,
}

#[tauri::command]
pub async fn definition_get(app: St<'_>, id: String, database: String, object: ObjectRef) -> Result<String> {
    let mut u = app.using(&id, &database).await?;
    let a = u.db.adapter.clone();
    let o = ObjectInfo { kind: object.kind, schema: object.schema, name: object.name, id: object.id, detail: object.detail };
    a.definition(&mut **u, &o).await
}

#[tauri::command]
pub async fn ddl_plan(app: St<'_>, id: String, changes: Vec<Change>) -> Result<DdlPlan> {
    ddl::plan(app.sql.get(&id)?.info.engine, &changes)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Statements {
    #[serde(default)]
    before: Vec<String>,
    statements: Vec<String>,
    #[serde(default)]
    after: Vec<String>,
    transactional: bool,
    /// Undo everything at the end
    #[serde(default)]
    trial: bool,
}

/// Runs exactly the statements that were shown in the preview.
#[tauri::command]
pub async fn ddl_run(app: St<'_>, id: String, database: String, plan: Statements, op: Option<String>) -> Result<DdlDone> {
    let mut u = app.using(&id, &database).await?.exclusive();
    u.writable()?;
    let cancel = u.canceller();
    let r = app
        .limited(op.as_deref(), 0, cancel, ddl::run(&mut **u, &plan.before, &plan.statements, &plan.after, plan.transactional, plan.trial))
        .await?;
    // Statements such as SET may have changed the session, so it is not reused.
    Ok(r)
}

// ---- administration ----

#[tauri::command]
pub async fn metrics_get(app: St<'_>, id: String, database: String) -> Result<Vec<Metric>> {
    let list = if let Ok(r) = app.redis(&id) {
        r.metrics().await?
    } else if let Ok(m) = app.mongo(&id) {
        m.metrics().await?
    } else {
        let mut u = app.using(&id, &database).await?;
        let a = u.db.adapter.clone();
        a.metrics(&mut **u).await?
    };
    if app.settings().monitor_history {
        let values: Vec<(&str, f64)> = list.iter().filter_map(|m| Some((m.key, m.value?))).collect();
        app.store.add_samples(&id, now_ms() as i64, &values)?;
    }
    Ok(list)
}

#[tauri::command]
pub async fn metrics_history(app: St<'_>, id: String, since: i64) -> Result<Vec<(i64, String, f64)>> {
    app.store.samples(&id, since)
}

#[tauri::command]
pub async fn report_get(app: St<'_>, id: String, database: String, name: String, op: Option<String>) -> Result<Grid> {
    let mut u = app.using(&id, &database).await?;
    let (a, secs, cancel) = (u.db.adapter.clone(), u.open.profile.query_timeout_secs, u.canceller());
    app.limited(op.as_deref(), secs, cancel, a.report(&mut **u, &name)).await
}

/// Stops the running statement of another session, or the whole session.
#[tauri::command]
pub async fn session_stop(app: St<'_>, id: String, session: String, terminate: bool) -> Result<()> {
    let mut u = app.using(&id, "").await?;
    match u.db.engine {
        Engine::Postgres => admin::stop_session(&mut **u, &session, terminate).await,
        e if e.is_mysql() => {
            let n: u64 = session.parse().map_err(|_| Error::invalid("This is not a session number."))?;
            u.exec(&format!("KILL {} {n}", if terminate { "CONNECTION" } else { "QUERY" }), &[]).await.map(drop)
        }
        e => Err(Error::unsupported(format!("{} has no sessions.", e.label()))),
    }
}

fn only_postgres(e: Engine) -> Result<()> {
    if e == Engine::Postgres {
        Ok(())
    } else {
        Err(Error::unsupported(format!("Roles are managed for PostgreSQL only, not for {}.", e.label())))
    }
}

#[tauri::command]
pub async fn roles_list(app: St<'_>, id: String) -> Result<Vec<roles::Role>> {
    let mut u = app.using(&id, "").await?;
    only_postgres(u.db.engine)?;
    roles::list(&mut **u).await
}

#[tauri::command]
pub async fn role_privileges(app: St<'_>, id: String, database: String, role: String) -> Result<Vec<roles::Privilege>> {
    let mut u = app.using(&id, &database).await?;
    only_postgres(u.db.engine)?;
    roles::privileges(&mut **u, &role).await
}

#[tauri::command]
pub async fn role_plan(change: roles::RoleChange) -> Result<DdlPlan> {
    roles::plan(&change)
}

/// The password is hashed here, so it appears in no log of the server.
#[tauri::command]
pub async fn role_password(app: St<'_>, id: String, role: String, password: bakudb_core::config::Secret) -> Result<()> {
    let mut u = app.using(&id, "").await?;
    only_postgres(u.db.engine)?;
    u.writable()?;
    roles::set_password(&mut **u, &role, &password).await
}

// ---- comparison and code ----

#[derive(Deserialize)]
pub struct Side {
    id: String,
    database: String,
    schema: String,
}

#[derive(Serialize)]
pub struct Compared {
    #[serde(flatten)]
    migration: Migration,
    script: String,
}

async fn read_side(app: &St<'_>, s: &Side) -> Result<Snapshot> {
    // Reading PostgreSQL changes the search path inside a transaction.
    let mut u = app.using(&s.id, &s.database).await?.exclusive();
    let a = u.db.adapter.clone();
    let r = compare::snapshot(&*a, &mut **u, &s.schema).await?;
    u.finish();
    Ok(r)
}

/// What would make `target` like `source`. Nothing is changed.
#[tauri::command]
pub async fn compare_run(app: St<'_>, source: Side, target: Side) -> Result<Compared> {
    let (a, b) = (app.sql.get(&source.id)?.info.engine, app.sql.get(&target.id)?.info.engine);
    compare::check_engines(a, b)?;
    let (x, y) = tokio::join!(read_side(&app, &source), read_side(&app, &target));
    let (mut x, y) = (x?, y?);
    if !x.exists && a != Engine::Sqlite {
        return Err(Error::new(Kind::NotFound, format!("The schema “{}” does not exist in the source.", source.schema)));
    }
    let mut u = app.using(&source.id, &source.database).await?;
    let ad = u.db.adapter.clone();
    compare::complete(&*ad, &mut **u, &mut x, &y).await?;
    let migration = compare::compare(a, &x, &y)?;
    Ok(Compared { script: migration.script(), migration })
}

/// An empty list of tables means all of them.
#[tauri::command]
pub async fn code_generate(
    app: St<'_>,
    id: String,
    database: String,
    schema: String,
    tables: Vec<String>,
    target: codegen::Target,
) -> Result<Code> {
    let mut u = app.using(&id, &database).await?;
    let a = u.db.adapter.clone();
    let mut list = a.tables(&mut **u, &schema, None).await?;
    list.retain(|t| if tables.is_empty() { t.extension.is_none() } else { tables.contains(&t.name) });
    if u.db.engine.is_mysql() && target == codegen::Target::Sql {
        for t in &mut list {
            t.definition = adapter::table(&*a, &mut **u, &schema, &t.name).await?.definition;
        }
    }
    if list.is_empty() {
        return Err(Error::new(Kind::NotFound, "There are no tables to generate code for."));
    }
    Ok(codegen::generate(u.db.engine, target, &list))
}

// ---- diagrams ----

#[tauri::command]
pub async fn diagram_get(app: St<'_>, id: String, database: String, schema: String) -> Result<Option<serde_json::Value>> {
    app.store.diagram(&id, &database, &schema)
}

#[tauri::command]
pub async fn diagram_set(app: St<'_>, id: String, database: String, schema: String, data: serde_json::Value) -> Result<()> {
    app.store.save_diagram(&id, &database, &schema, &data)
}

#[tauri::command]
pub async fn diagrams_list(app: St<'_>) -> Result<Vec<(String, String, String)>> {
    app.store.diagrams()
}
