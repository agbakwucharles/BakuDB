//! The interface to the front end. Commands are thin: the work happens in `bakudb-core`.

pub mod connections;
pub mod explore;
pub mod files;
pub mod nosql;
pub mod query;

use crate::{
    logging,
    settings::Settings,
    state::{AppInfo, PickRequest, St},
};
use bakudb_core::error::{Error, Kind, Result};
use serde_json::Value;

#[tauri::command]
pub async fn app_info(app: St<'_>) -> Result<AppInfo> {
    Ok(AppInfo { version: env!("CARGO_PKG_VERSION"), os: std::env::consts::OS, data_dir: app.data_dir.display().to_string() })
}

#[tauri::command]
pub async fn settings_get(app: St<'_>) -> Result<Settings> {
    Ok(app.settings())
}

#[tauri::command]
pub async fn settings_set(app: St<'_>, settings: Settings) -> Result<Settings> {
    let s = settings.check();
    app.store.set("settings", &s)?;
    logging::set_level(&s.log_level);
    app.store.trim(s.history_days, s.history_max, s.monitor_history_days)?;
    *app.settings.write().unwrap() = s.clone();
    Ok(s)
}

const MAX_STATE: usize = 8 * 1024 * 1024;

/// Window layout, open tabs, and the options last used in a dialog
#[tauri::command]
pub async fn state_get(app: St<'_>, key: String) -> Result<Option<Value>> {
    app.store.get(&format!("ui.{key}"))
}

#[tauri::command]
pub async fn state_set(app: St<'_>, key: String, value: Value) -> Result<()> {
    if value.to_string().len() > MAX_STATE {
        return Err(Error::invalid("This is too large to be remembered."));
    }
    app.store.set(&format!("ui.{key}"), &value)
}

#[tauri::command]
pub async fn file_pick(app: St<'_>, request: PickRequest) -> Result<Option<String>> {
    Ok(app.desktop.pick(request).await.map(|p| app.grant(p)))
}

/// `base64` for images
#[tauri::command]
pub async fn file_save(app: St<'_>, path: String, content: String, base64: bool) -> Result<()> {
    use base64::Engine as _;
    let p = app.granted(&path)?;
    let bytes = if base64 {
        base64::engine::general_purpose::STANDARD.decode(content).map_err(|_| Error::new(Kind::Internal, "The image is not readable."))?
    } else {
        content.into_bytes()
    };
    Ok(tokio::fs::write(p, bytes).await?)
}

#[tauri::command]
pub async fn clipboard_copy(app: St<'_>, text: String) -> Result<()> {
    app.desktop.copy(text)
}

#[tauri::command]
pub async fn job_cancel(app: St<'_>, job: String) -> Result<()> {
    app.stop_job(&job);
    app.sql.cancel(&job).await
}
