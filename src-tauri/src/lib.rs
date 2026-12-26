pub mod commands;
pub mod logging;
pub mod secrets;
pub mod settings;
pub mod state;
pub mod store;

use async_trait::async_trait;
use bakudb_core::error::{Error, Kind, Result};
use serde_json::Value;
use state::{App, Desktop, PickRequest};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tauri::{AppHandle, Emitter, Manager, RunEvent};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::DialogExt;

struct Native(AppHandle);

#[async_trait]
impl Desktop for Native {
    async fn pick(&self, r: PickRequest) -> Option<PathBuf> {
        let mut d = self.0.dialog().file().set_title(&r.title);
        if let Some(w) = self.0.get_webview_window("main") {
            d = d.set_parent(&w);
        }
        if !r.name.is_empty() {
            d = d.set_file_name(&r.name);
        }
        for (label, ext) in &r.filters {
            d = d.add_filter(label, &ext.iter().map(String::as_str).collect::<Vec<_>>());
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let done = move |p: Option<tauri_plugin_dialog::FilePath>| drop(tx.send(p));
        match r.mode.as_str() {
            "save" => d.save_file(done),
            "folder" => d.pick_folder(done),
            _ => d.pick_file(done),
        }
        rx.await.ok().flatten()?.into_path().ok()
    }
    fn copy(&self, text: String) -> Result<()> {
        self.0.clipboard().write_text(text).map_err(|e| Error::new(Kind::Io, format!("The clipboard is not available: {e}")))
    }
    fn emit(&self, event: &str, payload: Value) {
        if let Err(e) = self.0.emit(event, payload) {
            log::warn!("Could not deliver {event}: {e}");
        }
    }
}

/// The configuration of the app. It is embedded once, here.
pub fn context<R: tauri::Runtime>() -> tauri::Context<R> {
    tauri::generate_context!()
}

/// Registers the commands. Tests use it with their own window.
pub fn commands<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder.invoke_handler(tauri::generate_handler![
        commands::app_info,
        commands::settings_get,
        commands::settings_set,
        commands::state_get,
        commands::state_set,
        commands::file_pick,
        commands::file_save,
        commands::clipboard_copy,
        commands::job_cancel,
        commands::connections::profiles_list,
        commands::connections::profile_save,
        commands::connections::profile_duplicate,
        commands::connections::profile_delete,
        commands::connections::group_save,
        commands::connections::group_delete,
        commands::connections::favorite_set,
        commands::connections::url_parse,
        commands::connections::connection_templates,
        commands::connections::connection_test,
        commands::connections::connection_open,
        commands::connections::connection_close,
        commands::connections::host_trust,
        commands::connections::open_transactions,
        commands::connections::connection_state,
        commands::explore::databases_list,
        commands::explore::schemas_list,
        commands::explore::objects_list,
        commands::explore::objects_search,
        commands::explore::table_get,
        commands::explore::tables_get,
        commands::explore::definition_get,
        commands::explore::ddl_plan,
        commands::explore::ddl_run,
        commands::explore::metrics_get,
        commands::explore::metrics_history,
        commands::explore::report_get,
        commands::explore::session_stop,
        commands::explore::roles_list,
        commands::explore::role_privileges,
        commands::explore::role_plan,
        commands::explore::role_password,
        commands::explore::compare_run,
        commands::explore::code_generate,
        commands::explore::diagram_get,
        commands::explore::diagram_set,
        commands::explore::diagrams_list,
        commands::query::sql_split,
        commands::query::sql_run,
        commands::query::sql_cancel,
        commands::query::tab_close,
        commands::query::explain_run,
        commands::query::history_list,
        commands::query::history_delete,
        commands::query::saved_list,
        commands::query::saved_save,
        commands::query::saved_delete,
        commands::query::data_browse,
        commands::query::data_count,
        commands::query::data_value,
        commands::query::data_preview,
        commands::query::data_apply,
        commands::files::export_run,
        commands::files::export_rows,
        commands::files::import_preview,
        commands::files::import_check,
        commands::files::import_run,
        commands::files::script_run,
        commands::files::backup_tools,
        commands::files::backups_list,
        commands::files::backup_forget,
        commands::files::backup_run,
        commands::files::backup_reopen,
        commands::files::backup_inspect,
        commands::files::restore_target,
        commands::files::restore_run,
        commands::nosql::redis_info,
        commands::nosql::redis_server,
        commands::nosql::redis_scan,
        commands::nosql::redis_get,
        commands::nosql::redis_change,
        commands::nosql::redis_check,
        commands::nosql::redis_command,
        commands::nosql::mongo_databases,
        commands::nosql::mongo_collections,
        commands::nosql::mongo_stats,
        commands::nosql::mongo_find,
        commands::nosql::mongo_count,
        commands::nosql::mongo_aggregate,
        commands::nosql::mongo_explain,
        commands::nosql::mongo_indexes,
        commands::nosql::mongo_change,
        commands::nosql::mongo_command,
        commands::nosql::mongo_cancel,
    ])
}

/// The usual menu without “Close Window”, whose ⌘W closes a tab here. Quitting goes through the window, so that open
/// transactions and unsaved changes are asked about.
#[cfg(target_os = "macos")]
fn menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{AboutMetadata, MenuBuilder, MenuItemBuilder, SubmenuBuilder};
    let quit = MenuItemBuilder::with_id("quit", "Quit BakuDB").accelerator("Cmd+Q").build(app)?;
    let about = AboutMetadata { version: Some(env!("CARGO_PKG_VERSION").into()), ..Default::default() };
    let own = SubmenuBuilder::new(app, "BakuDB").about(Some(about)).separator().services().separator().hide().hide_others().show_all();
    let own = own.separator().item(&quit).build()?;
    let edit = SubmenuBuilder::new(app, "Edit").undo().redo().separator().cut().copy().paste().select_all().build()?;
    let window = SubmenuBuilder::new(app, "Window").minimize().maximize().separator().fullscreen().build()?;
    MenuBuilder::new(app).items(&[&own, &edit, &window]).build()
}

pub fn run() {
    let builder = tauri::Builder::default()
        // Two copies would write to the same local data.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }));
    #[cfg(target_os = "macos")]
    let builder = builder.menu(menu).on_menu_event(|app, e| {
        if e.id() == "quit" {
            match app.get_webview_window("main") {
                Some(w) => drop(w.close()),
                None => app.exit(0),
            }
        }
    });
    let builder = builder.plugin(tauri_plugin_dialog::init()).plugin(tauri_plugin_clipboard_manager::init()).setup(|app| {
        let dir = app.path().app_data_dir()?;
        let state = App::new(&dir, Arc::new(secrets::KeyringStore), Arc::new(Native(app.handle().clone())))?;
        log::info!("BakuDB {} started on {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS);
        app.manage(state);
        Ok(())
    });
    let app = match commands(builder).build(context()) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("BakuDB could not start: {e}");
            std::process::exit(1);
        }
    };
    app.run(|app, event| {
        if let RunEvent::Exit = event
            && let Some(state) = app.try_state::<Arc<App>>()
        {
            let state = state.inner().clone();
            // Servers roll back what was not committed, but they should hear about it from us.
            tauri::async_runtime::block_on(async {
                let _ = tokio::time::timeout(Duration::from_secs(5), state.shutdown()).await;
            });
            log::info!("BakuDB stopped");
        }
    });
}
