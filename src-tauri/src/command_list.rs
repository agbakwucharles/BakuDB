// Shared by build.rs, which turns each entry into a permission, and by the tests.
&[
    "app_info", "settings_get", "settings_set", "state_get", "state_set", "file_pick", "file_save",
    "clipboard_copy", "job_cancel",
    "profiles_list", "profile_save", "profile_duplicate", "profile_delete", "group_save", "group_delete", "favorite_set",
    "url_parse", "connection_templates", "connection_test", "connection_open", "connection_close", "host_trust",
    "open_transactions", "connection_state",
    "databases_list", "schemas_list", "objects_list", "objects_search", "table_get", "tables_get", "definition_get", "ddl_plan",
    "ddl_run", "metrics_get", "metrics_history", "report_get", "session_stop", "roles_list", "role_privileges", "role_plan",
    "role_password", "compare_run", "code_generate", "diagram_get", "diagram_set", "diagrams_list",
    "sql_split", "sql_run", "sql_cancel", "tab_close", "explain_run", "history_list", "history_delete", "saved_list",
    "saved_save", "saved_delete", "data_browse", "data_count", "data_value", "data_preview", "data_apply",
    "export_run", "export_rows", "import_preview", "import_check", "import_run", "script_run", "backup_tools", "backups_list",
    "backup_forget", "backup_run", "backup_reopen", "backup_inspect", "restore_target", "restore_run",
    "redis_info", "redis_server", "redis_scan", "redis_get", "redis_change", "redis_check", "redis_command", "mongo_databases",
    "mongo_collections", "mongo_stats", "mongo_find", "mongo_count", "mongo_aggregate", "mongo_explain", "mongo_indexes",
    "mongo_change", "mongo_command", "mongo_cancel",
]
