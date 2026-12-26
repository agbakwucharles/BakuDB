//! Calls the commands through Tauri's IPC layer, with the permissions of the real app.

use async_trait::async_trait;
use bakudb_core::error::Result;
use bakudb_lib::{
    commands, context,
    secrets::{MemoryStore, SecretKind, SecretStore},
    state::{App, Desktop, PickRequest},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, Mutex, atomic::Ordering},
};
use tauri::{
    Manager,
    test::{INVOKE_KEY, MockRuntime, get_ipc_response, mock_builder},
    webview::InvokeRequest,
};

const COMMANDS: &[&str] = include!("../src/command_list.rs");

#[test]
fn lists_agree() {
    let listed: BTreeSet<&str> = COMMANDS.iter().copied().collect();
    assert_eq!(listed.len(), COMMANDS.len(), "a command is listed twice");
    let handled: BTreeSet<&str> = include_str!("../src/lib.rs")
        .lines()
        .filter_map(|l| l.trim().strip_prefix("commands::")?.strip_suffix(','))
        .filter_map(|l| l.rsplit("::").next())
        .collect();
    assert_eq!(listed, handled);
    let cap: Value = serde_json::from_str(include_str!("../capabilities/main.json")).unwrap();
    let allowed: BTreeSet<String> = cap["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p.as_str()?.strip_prefix("allow-").map(|p| p.replace('-', "_")))
        .collect();
    assert_eq!(listed.iter().map(ToString::to_string).collect::<BTreeSet<_>>(), allowed);
}

#[derive(Default)]
struct Fake {
    picks: Mutex<Vec<PathBuf>>,
    clipboard: Mutex<String>,
    events: Mutex<Vec<(String, Value)>>,
}

#[async_trait]
impl Desktop for Fake {
    async fn pick(&self, _: PickRequest) -> Option<PathBuf> {
        self.picks.lock().unwrap().pop()
    }
    fn copy(&self, text: String) -> Result<()> {
        *self.clipboard.lock().unwrap() = text;
        Ok(())
    }
    fn emit(&self, event: &str, payload: Value) {
        self.events.lock().unwrap().push((event.into(), payload));
    }
}

struct Host {
    app: tauri::App<MockRuntime>,
    desktop: Arc<Fake>,
    secrets: Arc<MemoryStore>,
    dir: tempfile::TempDir,
}

impl Host {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (desktop, secrets) = (Arc::new(Fake::default()), Arc::new(MemoryStore::default()));
        let app = commands(mock_builder()).build(context()).unwrap();
        app.manage(App::new(&dir.path().join("data"), secrets.clone(), desktop.clone()).unwrap());
        tauri::WebviewWindowBuilder::new(&app, "main", Default::default()).build().unwrap();
        Self { app, desktop, secrets, dir }
    }
    fn call(&self, cmd: &str, args: Value) -> std::result::Result<Value, Value> {
        let w = self.app.get_webview_window("main").unwrap();
        let url = if cfg!(windows) { "http://tauri.localhost" } else { "tauri://localhost" };
        get_ipc_response(
            &w,
            InvokeRequest {
                cmd: cmd.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: url.parse().unwrap(),
                body: args.into(),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.into(),
            },
        )
        .map(|b| b.deserialize().unwrap())
    }
    fn ok(&self, cmd: &str, args: Value) -> Value {
        self.call(cmd, args).unwrap_or_else(|e| panic!("{cmd}: {e}"))
    }
    fn err(&self, cmd: &str, args: Value) -> String {
        self.call(cmd, args).expect_err(cmd)["kind"].as_str().unwrap_or("?").into()
    }
    fn pick(&self, name: &str) -> String {
        self.desktop.picks.lock().unwrap().push(self.dir.path().join(name));
        self.ok("file_pick", json!({ "request": { "title": "", "mode": "save" } })).as_str().unwrap().into()
    }
}

#[test]
fn one_session() {
    let h = Host::new();
    let file = h.dir.path().join("shop.db");
    rusqlite::Connection::open(&file)
        .unwrap()
        .execute_batch(
            "CREATE TABLE item(id INTEGER PRIMARY KEY, name TEXT NOT NULL, price REAL);
             INSERT INTO item VALUES (1,'one',1.5),(2,'two',NULL);",
        )
        .unwrap();

    // Profiles and credentials
    let saved = h.ok(
        "profile_save",
        json!({ "profile": { "engine": "sqlite", "name": "Shop", "file": file }, "password": "hunter2", "sshSecret": null }),
    );
    let id = saved["profile"]["id"].as_str().unwrap().to_string();
    assert_eq!(saved["hasPassword"], true);
    assert_eq!(h.secrets.get(&id, SecretKind::Password).unwrap().unwrap().as_str(), "hunter2");
    let listing = h.ok("profiles_list", json!({})).to_string();
    assert!(listing.contains("Shop") && !listing.contains("hunter2"));
    let copy = h.ok("profile_duplicate", json!({ "id": id }))["profile"]["id"].as_str().unwrap().to_string();
    h.ok("profile_delete", json!({ "id": copy }));
    assert!(h.secrets.get(&copy, SecretKind::Password).unwrap().is_none());

    // With a locked credential store, connections open without it, and a failed save leaves nothing behind.
    h.secrets.locked.store(true, Ordering::Relaxed);
    let another = |password: &str| json!({ "profile": { "engine": "sqlite", "name": "Other", "file": file }, "password": password });
    assert_eq!(h.err("profile_save", another("x")), "credentials");
    assert!(!h.ok("profiles_list", json!({})).to_string().contains("Other"));
    h.ok("connection_open", json!({ "id": id, "remember": false }));
    h.ok("connection_close", json!({ "id": id }));
    h.secrets.locked.store(false, Ordering::Relaxed);

    // Reading
    let opened = h.ok("connection_open", json!({ "id": id, "remember": false }));
    assert_eq!((&opened["info"]["kind"], &opened["info"]["engine"]), (&json!("sql"), &json!("sqlite")));
    let objects = h.ok("objects_list", json!({ "id": id, "database": "", "schema": "main", "kind": "table" }));
    assert_eq!(objects[0]["name"], "item");
    let browse = json!({ "schema": "main", "table": "item", "limit": 10, "sort": [{ "column": "id", "desc": true }] });
    let page = h.ok("data_browse", json!({ "id": id, "database": "", "browse": browse }));
    assert_eq!(page["rows"][0], json!(["2", "two", null]));

    // The editor, with history that hides passwords
    let run = |sql: &str, auto: bool, private: bool| {
        h.ok("sql_run", json!({ "id": id, "private": private, "request": { "tab": "t", "sql": sql, "limit": 100, "autocommit": auto, "stopOnError": true } }))
    };
    let r = run("SELECT count(*) AS n FROM item; SELECT 'PASSWORD ''x'''", true, false);
    assert_eq!(r["results"][0]["output"]["rows"], json!([["2"]]));
    run("SELECT 'secret question'", true, true);
    let history = h.ok("history_list", json!({ "text": "", "limit": 10 }));
    assert_eq!(history.as_array().unwrap().len(), 1);
    assert_eq!(run("DELETE FROM item", false, false)["tx"]["state"], "active");
    assert_eq!(h.ok("open_transactions", json!({})), 1);
    h.ok("tab_close", json!({ "id": id, "tab": "t" }));
    assert_eq!(h.ok("open_transactions", json!({})), 0);

    // Editing
    let change = json!([{ "kind": "update", "key": { "rowid": { "t": "text", "v": "1" } }, "values": { "name": { "t": "text", "v": "uno" } }, "original": { "name": { "t": "text", "v": "one" } } }]);
    let args = json!({ "id": id, "database": "", "schema": "main", "table": "item", "changes": change });
    assert!(h.ok("data_preview", args.clone()).as_str().unwrap().contains("UPDATE"));
    assert_eq!(h.ok("data_apply", args.clone())["updated"], 1);
    assert_eq!(h.err("data_apply", args), "conflict");

    // Files are accepted only after the dialog returned them.
    let sneaky = h.dir.path().join("sneaky.csv");
    let export = |path: Value| json!({ "id": id, "database": "", "what": { "kind": "table", "browse": browse }, "options": { "format": "csv", "header": true }, "path": path, "job": "j" });
    assert_eq!(h.err("export_run", export(json!(sneaky))), "permission");
    assert!(!sneaky.exists());
    let path = h.pick("items.csv");
    assert_eq!(h.ok("export_run", export(json!(path)))["rows"], 2);
    assert!(std::fs::read_to_string(&path).unwrap().contains("uno"));
    assert!(h.desktop.events.lock().unwrap().iter().all(|(n, p)| n == "job" && p["job"] == "j"));

    // Restoring needs the name of the destination.
    let backup = h.pick("shop.bak");
    h.ok("backup_run", json!({ "id": id, "database": "", "options": { "format": "sqlite" }, "path": backup, "job": "b" }));
    let target = h.ok("restore_target", json!({ "id": id, "database": "" }));
    assert_eq!(target[1], 1);
    let restore = |confirm: &Value| json!({ "id": id, "database": "", "format": "sqlite", "path": backup, "options": {}, "confirm": confirm, "job": "r" });
    assert_eq!(h.err("restore_run", restore(&json!("yes"))), "invalid");
    h.ok("restore_run", restore(&target[0]));
    let list = h.ok("backups_list", json!({}));
    assert_eq!(list.as_array().unwrap().iter().map(|b| b["status"].as_str().unwrap()).collect::<Vec<_>>(), ["done", "done"]);

    // Settings
    let s = h.ok("settings_set", json!({ "settings": { "historyEnabled": false, "rowLimit": 0 } }));
    assert_eq!(s["rowLimit"], 1);
    run("SELECT 1", true, false);
    assert_eq!(h.ok("history_list", json!({ "text": "SELECT 1", "limit": 10 })), json!([]));
    h.ok("clipboard_copy", json!({ "text": "copied" }));
    assert_eq!(*h.desktop.clipboard.lock().unwrap(), "copied");

    h.ok("connection_close", json!({ "id": id }));
    assert_eq!(h.err("databases_list", json!({ "id": id })), "connectionLost");
}

#[test]
fn read_only_profile() {
    let h = Host::new();
    let file = h.dir.path().join("ro.db");
    rusqlite::Connection::open(&file).unwrap().execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY); INSERT INTO t VALUES (1);").unwrap();
    let o = h.ok("connection_open", json!({ "profile": { "engine": "sqlite", "file": file, "readOnly": true }, "remember": false }));
    let id = &o["profile"]["id"];
    assert_eq!(o["info"]["readOnly"], true);
    let plan = json!({ "statements": ["DROP TABLE t"], "transactional": true });
    assert_eq!(h.err("ddl_run", json!({ "id": id, "database": "", "plan": plan })), "readOnly");
    let r = h.ok("sql_run", json!({ "id": id, "private": true, "request": { "tab": "t", "sql": "DROP TABLE t", "limit": 1, "autocommit": true, "stopOnError": true } }));
    assert!(r["results"][0]["error"].is_object());
    // Unsaved connections leave no trace in the list of profiles.
    assert_eq!(h.ok("profiles_list", json!({}))["profiles"], json!([]));
}
