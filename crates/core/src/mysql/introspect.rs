use crate::{
    adapter::*,
    error::{Error, Kind, Result},
    model::*,
    pg::introspect::{num, opt, text},
    sql::{self, literal, qualified},
};
use serde_json::{Map, Value};
use std::collections::HashMap;

const E: Engine = Engine::Mysql;

async fn version(s: &mut dyn Session) -> Result<(String, bool)> {
    let r = s.fetch("SELECT VERSION()", &[]).await?;
    let v = r.first().map(|r| text(r, 0)).unwrap_or_default();
    let maria = v.contains("MariaDB");
    Ok((v, maria))
}

pub async fn info(s: &mut dyn Session) -> Result<ServerInfo> {
    let (v, maria) = version(s).await?;
    let r = s.fetch("SELECT CURRENT_USER(), DATABASE(), @@session.sql_mode", &[]).await?;
    let r = r.first().ok_or_else(|| Error::internal("No answer"))?;
    let tls = s.fetch("SHOW SESSION STATUS LIKE 'Ssl_cipher'", &[]).await.ok().and_then(|r| r.first().map(|r| !text(r, 1).is_empty()));
    let read_only = s.fetch(if maria { "SELECT @@session.tx_read_only" } else { "SELECT @@session.transaction_read_only" }, &[]).await?;
    let mut notes = Vec::new();
    if !maria && v.starts_with('5') {
        notes.push("BakuDB is tested with MySQL 8.4. Some views may not work with this version.".into());
    }
    if text(r, 2).contains("ANSI_QUOTES") {
        notes.push("This server uses ANSI_QUOTES, so double quotes mark names. BakuDB reads them as text when it splits scripts.".into());
    }
    use ObjectKind::*;
    Ok(ServerInfo {
        engine: if maria { Engine::Mariadb } else { E },
        version: v,
        user: opt(r, 0),
        database: opt(r, 1),
        default_schema: opt(r, 1),
        encrypted: tls,
        read_only: read_only.first().map(|r| text(r, 0)).as_deref() == Some("1"),
        superuser: None,
        notes,
        capabilities: Capabilities {
            sql: true,
            schemas: true,
            object_kinds: vec![Table, View, Procedure, Function, Trigger, Index, Event],
            edit_data: true,
            transactions: true,
            savepoints: true,
            isolation_levels: vec!["READ UNCOMMITTED", "READ COMMITTED", "REPEATABLE READ", "SERIALIZABLE"],
            explain: true,
            explain_analyze: true,
            monitoring: true,
            sessions: true,
            slow_queries: true,
            roles: true,
            create_schema: true,
            alter_column: true,
            alter_constraints: true,
            comments: true,
            backup: true,
            ..Default::default()
        },
    })
}

pub async fn schemas(s: &mut dyn Session) -> Result<Vec<SchemaInfo>> {
    let rows = s.fetch("SELECT schema_name, schema_name IN ('mysql','sys','information_schema','performance_schema') FROM information_schema.schemata ORDER BY 2, 1", &[]).await?;
    Ok(rows.iter().map(|r| SchemaInfo { name: text(r, 0), system: text(r, 1) == "1", owner: None }).collect())
}

pub async fn objects(s: &mut dyn Session, schema: Option<&str>, kind: ObjectKind, needle: &str, limit: usize) -> Result<Vec<ObjectInfo>> {
    let (sch, name, detail, from) = match kind {
        ObjectKind::Table => ("table_schema", "table_name", "NULL", "tables WHERE table_type IN ('BASE TABLE','SYSTEM VERSIONED')"),
        ObjectKind::View => ("table_schema", "table_name", "NULL", "tables WHERE table_type IN ('VIEW','SYSTEM VIEW')"),
        ObjectKind::Function => ("routine_schema", "routine_name", "NULL", "routines WHERE routine_type = 'FUNCTION'"),
        ObjectKind::Procedure => ("routine_schema", "routine_name", "NULL", "routines WHERE routine_type = 'PROCEDURE'"),
        ObjectKind::Trigger => ("trigger_schema", "trigger_name", "CONCAT('on ', event_object_table)", "triggers WHERE 1 = 1"),
        ObjectKind::Index => {
            ("table_schema", "index_name", "CONCAT('on ', table_name)", "statistics WHERE seq_in_index = 1 AND index_name <> 'PRIMARY'")
        }
        ObjectKind::Event => ("event_schema", "event_name", "status", "events WHERE 1 = 1"),
        _ => return Ok(vec![]),
    };
    let visible = if schema.is_none() {
        format!(" AND {sch} NOT IN ('mysql','sys','information_schema','performance_schema')")
    } else {
        String::new()
    };
    let rows = s
        .fetch(
            &format!("SELECT {sch}, {name}, {detail} FROM information_schema.{from} AND (? IS NULL OR {sch} = ?) AND LOCATE(LOWER(?), LOWER({name})) > 0{visible} ORDER BY 2, 3 LIMIT {limit}"),
            &[schema.into(), schema.into(), needle.into()],
        )
        .await?;
    Ok(rows.iter().map(|r| ObjectInfo { kind, schema: text(r, 0), name: text(r, 1), id: None, detail: opt(r, 2) }).collect())
}

fn category_of(t: &str, full: &str) -> Category {
    match t {
        "tinyint" if full.starts_with("tinyint(1)") => Category::Bool,
        "tinyint" | "smallint" | "mediumint" | "int" | "bigint" | "decimal" | "float" | "double" | "year" => Category::Number,
        "json" => Category::Json,
        "enum" => Category::Enum,
        "date" | "datetime" | "timestamp" | "time" => Category::Date,
        "uuid" => Category::Uuid,
        "char" | "varchar" | "tinytext" | "text" | "mediumtext" | "longtext" | "set" => Category::Text,
        t if t.ends_with("blob") || t.ends_with("binary") || t == "bit" => Category::Binary,
        _ => Category::Other,
    }
}

fn enum_values(full: &str) -> Option<Vec<String>> {
    let inner = full.strip_prefix("enum(")?.strip_suffix(')')?;
    let toks = sql::lex::tokens(E, inner);
    Some(toks.iter().filter(|t| t.kind == sql::lex::Tok::Str).map(|t| inner[t.start + 1..t.end - 1].replace("''", "'")).collect())
}

pub async fn tables(s: &mut dyn Session, schema: &str, only: Option<&str>) -> Result<Vec<TableDetail>> {
    let (_, maria) = version(s).await?;
    let p: [Param; 3] = [schema.into(), only.into(), only.into()];
    let filter = |t: &str| format!("{t}table_schema = ? AND (? IS NULL OR {t}table_name = ?)");
    let rows = s
        .fetch(
            &format!("SELECT table_name, table_type, table_comment, table_rows, data_length + index_length FROM information_schema.tables WHERE {} ORDER BY table_name", filter("")),
            &p,
        )
        .await?;
    let mut out: Vec<TableDetail> = rows
        .iter()
        .map(|r| {
            let view = text(r, 1).contains("VIEW");
            TableDetail {
                schema: schema.into(),
                name: text(r, 0),
                kind: if view { "view" } else { "table" }.into(),
                comment: opt(r, 2).filter(|c| !c.is_empty() && !view),
                estimated_rows: num(r, 3),
                size_bytes: num(r, 4),
                ..Default::default()
            }
        })
        .collect();
    let index: HashMap<String, usize> = out.iter().enumerate().map(|(n, t)| (t.name.clone(), n)).collect();

    let rows = s
        .fetch(
            &format!("SELECT table_name, column_name, column_type, data_type, is_nullable, column_default, extra, generation_expression, column_comment FROM information_schema.columns WHERE {} ORDER BY table_name, ordinal_position", filter("")),
            &p,
        )
        .await?;
    for r in &rows {
        let Some(&n) = index.get(&text(r, 0)) else { continue };
        let (full, kind, extra) = (text(r, 2), text(r, 3), text(r, 6).to_lowercase());
        let category = category_of(&kind, &full);
        let default = opt(r, 5).and_then(|d| {
            if maria {
                (d != "NULL").then_some(d)
            } else if extra.contains("default_generated") {
                let bare = d.to_uppercase().starts_with("CURRENT_TIMESTAMP") || d.to_uppercase().starts_with("NOW(");
                Some(if bare { d } else { format!("({d})") })
            } else if category == Category::Number || (category == Category::Bool) || d.starts_with("b'") {
                Some(d)
            } else {
                Some(literal(E, &d))
            }
        });
        out[n].columns.push(ColumnDef {
            name: text(r, 1),
            category: Some(category),
            nullable: text(r, 4) == "YES",
            default,
            identity: extra.contains("auto_increment").then(|| "auto_increment".into()),
            generated: opt(r, 7).filter(|g| !g.is_empty()),
            comment: opt(r, 8).filter(|c| !c.is_empty()),
            enum_values: enum_values(&full),
            type_name: full,
        });
    }

    let rows = s
        .fetch(
            &format!(
                "SELECT k.table_name, k.constraint_name, c.constraint_type, k.column_name, k.referenced_table_schema, k.referenced_table_name, k.referenced_column_name, r.update_rule, r.delete_rule
                 FROM information_schema.key_column_usage k
                 JOIN information_schema.table_constraints c ON c.constraint_schema = k.constraint_schema AND c.constraint_name = k.constraint_name AND c.table_name = k.table_name AND c.table_schema = k.table_schema
                 LEFT JOIN information_schema.referential_constraints r ON r.constraint_schema = k.constraint_schema AND r.constraint_name = k.constraint_name AND r.table_name = k.table_name
                 WHERE {} ORDER BY k.table_name, k.constraint_name, k.ordinal_position",
                filter("k.")
            ),
            &p,
        )
        .await?;
    for r in &rows {
        let Some(&n) = index.get(&text(r, 0)) else { continue };
        let t = &mut out[n];
        let (name, column) = (opt(r, 1), text(r, 3));
        match text(r, 2).as_str() {
            "PRIMARY KEY" => t.primary_key.get_or_insert_with(KeyDef::default).columns.push(column),
            "UNIQUE" => match t.uniques.iter_mut().find(|u| u.name == name) {
                Some(u) => u.columns.push(column),
                None => t.uniques.push(KeyDef { name, columns: vec![column] }),
            },
            "FOREIGN KEY" => {
                let action = |v: Option<String>| v.filter(|v| v != "NO ACTION" && v != "RESTRICT");
                if !t.foreign_keys.iter().any(|f| f.name == name) {
                    t.foreign_keys.push(FkDef {
                        name: name.clone(),
                        ref_schema: text(r, 4),
                        ref_table: text(r, 5),
                        on_update: action(opt(r, 7)),
                        on_delete: action(opt(r, 8)),
                        ..Default::default()
                    });
                }
                if let Some(f) = t.foreign_keys.iter_mut().find(|f| f.name == name) {
                    f.columns.push(column);
                    f.ref_columns.push(text(r, 6));
                }
            }
            _ => {}
        }
    }

    // MariaDB names the table in the list of checks. In MySQL it has to be joined.
    let checks = if maria {
        "SELECT c.table_name, c.constraint_name, c.check_clause FROM information_schema.check_constraints c WHERE c.constraint_schema = ? AND (? IS NULL OR c.table_name = ?)".to_string()
    } else {
        format!(
            "SELECT t.table_name, c.constraint_name, c.check_clause FROM information_schema.check_constraints c
             JOIN information_schema.table_constraints t ON t.constraint_schema = c.constraint_schema AND t.constraint_name = c.constraint_name AND t.constraint_type = 'CHECK' WHERE {}",
            filter("t.")
        )
    };
    // Servers before 8.0.16 have no such table.
    for r in s.fetch(&checks, &p).await.unwrap_or_default() {
        if let Some(&n) = index.get(&text(&r, 0)) {
            let clause = text(&r, 2);
            let expression = clause
                .strip_prefix('(')
                .and_then(|c| c.strip_suffix(')'))
                .filter(|c| sql::split::check_expression(E, c).is_ok())
                .unwrap_or(&clause)
                .into();
            out[n].checks.push(CheckDef { name: opt(&r, 1), expression });
        }
    }

    let rows = s
        .fetch(
            &format!("SELECT table_name, index_name, non_unique, index_type, COALESCE(column_name, '(expression)') FROM information_schema.statistics WHERE {} ORDER BY table_name, index_name = 'PRIMARY' DESC, index_name, seq_in_index", filter("")),
            &p,
        )
        .await?;
    for r in &rows {
        let Some(&n) = index.get(&text(r, 0)) else { continue };
        let t = &mut out[n];
        let name = text(r, 1);
        match t.indexes.last_mut().filter(|i| i.name == name) {
            Some(i) => i.columns.push(text(r, 4)),
            None => t.indexes.push(IndexDef {
                unique: text(r, 2) == "0",
                constraint: name == "PRIMARY",
                method: opt(r, 3),
                columns: vec![text(r, 4)],
                name,
                ..Default::default()
            }),
        }
    }
    for t in &mut out {
        for i in &mut t.indexes {
            let cols = sql::dialect::list(E, &i.columns);
            i.definition = format!(
                "CREATE {}INDEX {} ON {} ({cols})",
                if i.unique { "UNIQUE " } else { "" },
                sql::ident(E, &i.name),
                qualified(E, schema, &t.name)
            );
        }
    }

    let rows = s
        .fetch(
            "SELECT event_object_table, trigger_name, action_timing, event_manipulation, action_statement FROM information_schema.triggers WHERE event_object_schema = ? AND (? IS NULL OR event_object_table = ?) ORDER BY trigger_name",
            &p,
        )
        .await?;
    for r in &rows {
        if let Some(&n) = index.get(&text(r, 0)) {
            let definition = format!(
                "CREATE TRIGGER {} {} {} ON {} FOR EACH ROW {}",
                qualified(E, schema, &text(r, 1)),
                text(r, 2),
                text(r, 3),
                qualified(E, schema, &text(r, 0)),
                text(r, 4)
            );
            out[n].triggers.push(NamedDef { name: text(r, 1), definition });
        }
    }
    for t in &mut out {
        t.pick_row_key();
        // One statement per table, so it is only read when a single table is opened.
        if only.is_some() {
            t.definition = show_create(s, if t.kind == "view" { "VIEW" } else { "TABLE" }, schema, &t.name).await.ok();
        }
    }
    Ok(out)
}

async fn show_create(s: &mut dyn Session, what: &str, schema: &str, name: &str) -> Result<String> {
    let r = s.fetch(&format!("SHOW CREATE {what} {}", qualified(E, schema, name)), &[]).await?;
    let r = r.first().ok_or_else(|| Error::new(Kind::NotFound, format!("{name} does not exist.")))?;
    r.iter()
        .filter_map(Cell::text)
        .find(|v| v.starts_with("CREATE"))
        .map(Into::into)
        .ok_or_else(|| Error::new(Kind::Permission, "Your user may not see this definition."))
}

pub async fn definition(s: &mut dyn Session, o: &ObjectInfo) -> Result<String> {
    let what = match o.kind {
        ObjectKind::Table => "TABLE",
        ObjectKind::View => "VIEW",
        ObjectKind::Function => "FUNCTION",
        ObjectKind::Procedure => "PROCEDURE",
        ObjectKind::Trigger => "TRIGGER",
        ObjectKind::Event => "EVENT",
        ObjectKind::Index => {
            let table = o.detail.as_deref().and_then(|d| d.strip_prefix("on ")).unwrap_or_default();
            let t = tables(s, &o.schema, Some(table)).await?.pop();
            return t
                .and_then(|t| t.indexes.into_iter().find(|i| i.name == o.name))
                .map(|i| format!("{};", i.definition))
                .ok_or_else(|| Error::new(Kind::NotFound, "The index does not exist."));
        }
        _ => return Err(Error::unsupported("This object has no definition.")),
    };
    let body = show_create(s, what, &o.schema, &o.name).await?;
    // Routine bodies contain semicolons, so the script needs another delimiter.
    Ok(if matches!(what, "TABLE" | "VIEW") { format!("{body};") } else { format!("DELIMITER //\n{body}//\nDELIMITER ;") })
}

pub async fn explain(s: &mut dyn Session, sql_text: &str, analyze: bool) -> Result<Plan> {
    let list = sql::split(E, sql_text);
    let [st] = list.as_slice() else { return Err(Error::invalid("Select exactly one statement to explain.")) };
    let (_, maria) = version(s).await?;
    if analyze && !matches!(st.class, sql::Class::Read) {
        return Err(Error::unsupported(
            "Measured plans are limited to queries here, because schema and data changes could not be undone reliably.",
        ));
    }
    let sql = match (maria, analyze) {
        (true, true) => format!("ANALYZE FORMAT=JSON {}", st.text),
        (true, false) => format!("EXPLAIN FORMAT=JSON {}", st.text),
        (false, true) => format!("EXPLAIN ANALYZE {}", st.text),
        (false, false) => format!("EXPLAIN FORMAT=TREE {}", st.text),
    };
    let out = s.run(&sql, 100).await?;
    let raw = out.rows.iter().filter_map(|r| r.first()?.text()).collect::<Vec<_>>().join("\n");
    let note =
        if analyze { "The query ran, and the times were measured." } else { "Estimates of the query planner. The statement was not run." };
    let plan = Plan { measured: analyze, notes: vec![note.into()], ..Default::default() };
    if !maria {
        return Ok(Plan { root: tree(&raw), raw, ..plan });
    }
    let v: Value = serde_json::from_str(&raw).unwrap_or_default();
    let ms = |part: &str| v[part]["r_total_time_ms"].as_f64();
    Ok(Plan {
        planning_ms: ms("query_optimization"),
        execution_ms: ms("query_block"),
        root: v.get("query_block").and_then(Value::as_object).map(|b| maria_step("query_block", b)),
        raw,
        ..plan
    })
}

/// Cost and time of all steps together, as far as they are known
fn below(steps: &[PlanNode]) -> (Option<f64>, Option<f64>) {
    let sum = |f: fn(&PlanNode) -> Option<f64>| steps.iter().filter_map(f).reduce(|a, b| a + b);
    (sum(|s| s.total_cost), sum(|s| Some(s.actual_ms? * s.loops.unwrap_or(1.0))))
}

/// A step of MariaDB's JSON. Steps are objects that contain further steps, directly or in lists.
fn maria_step(name: &str, o: &Map<String, Value>) -> PlanNode {
    let mut n = PlanNode { title: name.replace(['_', '-'], " "), ..Default::default() };
    if let Some(c) = n.title.get_mut(..1) {
        c.make_ascii_uppercase();
    }
    let num = |k: &str| o.get(k).and_then(Value::as_f64);
    for (k, v) in o {
        match v {
            Value::Object(x) if k == "r_engine_stats" => n.details.extend(x.iter().map(|(k, v)| (k.replace('_', " "), v.to_string()))),
            Value::Object(x) => n.children.push(maria_step(k, x)),
            Value::Array(list) if list.iter().any(Value::is_object) => {
                let steps = list.iter().filter_map(Value::as_object).flatten();
                let children: Vec<_> = steps.filter_map(|(k, v)| Some(maria_step(k, v.as_object()?))).collect();
                let (total_cost, actual_ms) = below(&children);
                n.children.push(PlanNode { total_cost, actual_ms, children, ..maria_step(k, &Map::new()) });
            }
            Value::Array(list) => {
                n.details.push((
                    k.replace('_', " "),
                    list.iter().map(|v| v.as_str().map_or(v.to_string(), Into::into)).collect::<Vec<_>>().join(", "),
                ));
            }
            Value::Null => {}
            Value::String(s) if k == "message" => n.title = s.clone(),
            Value::String(s) if k == "table_name" => n.target = Some(s.clone()),
            Value::String(s) if k == "access_type" => n.join_type = Some(s.clone()),
            _ if matches!(k.as_str(), "cost" | "loops" | "r_loops") || k.ends_with("_time_ms") => {}
            _ => n.details.push((k.replace('_', " "), v.as_str().map_or(v.to_string(), Into::into))),
        }
    }
    let rows = |rows: &str, percent: &str| Some(num(rows)? * num(percent).unwrap_or(100.0) / 100.0);
    n.estimated_rows = rows("rows", "filtered");
    n.actual_rows = rows("r_rows", "r_filtered");
    n.loops = num("r_loops");
    let (cost, ms) = below(&n.children);
    n.total_cost = num("cost").or(cost);
    let own = num("r_total_time_ms").or_else(|| Some(num("r_table_time_ms")? + num("r_other_time_ms").unwrap_or(0.0)));
    // Some steps report their time with what is below them, others without it. A smaller number cannot include it.
    let total = match (own, ms) {
        (Some(own), Some(ms)) if own < ms => Some(own + ms),
        _ => own.or(ms),
    };
    n.actual_ms = total.map(|t| t / n.loops.filter(|l| *l > 0.0).unwrap_or(1.0));
    n
}

/// Reads `-> Step  (cost=1.2 rows=3) (actual time=0.1..0.2 rows=3 loops=1)`, nested by indentation.
fn tree(raw: &str) -> Option<PlanNode> {
    let mut stack: Vec<(usize, PlanNode)> = Vec::new();
    fn close(stack: &mut Vec<(usize, PlanNode)>, indent: usize) {
        while stack.len() > 1 && stack.last().is_some_and(|l| l.0 >= indent) {
            if let (Some((_, done)), Some(parent)) = (stack.pop(), stack.last_mut()) {
                parent.1.children.push(done);
            }
        }
    }
    for line in raw.lines() {
        let Some(at) = line.find("-> ") else { continue };
        let body = &line[at + 3..];
        let after = |key: &str, from: &str| -> Option<f64> {
            let v = &from[from.find(key)? + key.len()..];
            v[..v.find([' ', ')']).unwrap_or(v.len())].rsplit("..").next()?.parse().ok()
        };
        let (est, act) = body.split_once("(actual").map_or((body, ""), |(a, b)| (a, b));
        let title = est.split("  (").next().unwrap_or(est).trim().to_string();
        let node = PlanNode {
            title,
            total_cost: after("cost=", est),
            estimated_rows: after("rows=", est),
            actual_ms: after("time=", act),
            actual_rows: after("rows=", act),
            loops: after("loops=", act),
            ..Default::default()
        };
        close(&mut stack, at);
        stack.push((at, node));
    }
    close(&mut stack, 0);
    stack.into_iter().next().map(|s| s.1)
}

pub async fn metrics(s: &mut dyn Session) -> Result<Vec<Metric>> {
    let rows = s.fetch("SHOW GLOBAL STATUS", &[]).await?;
    let v: HashMap<String, f64> = rows.iter().filter_map(|r| Some((text(r, 0), text(r, 1).parse().ok()?))).collect();
    let get = |k: &str| v.get(k).copied();
    let mut out = vec![
        Metric::new("connections", "Connections", "count", get("Threads_connected")),
        Metric::new("active", "Active connections", "count", get("Threads_running")),
        Metric::new(
            "idle",
            "Idle connections",
            "count",
            get("Threads_connected").zip(get("Threads_running")).map(|(a, b)| (a - b).max(0.0)),
        ),
        Metric::new("queries", "Queries", "total", get("Questions")),
        Metric::new("commits", "Commits", "total", get("Handler_commit")),
        Metric::new("rollbacks", "Rollbacks", "total", get("Handler_rollback")),
        Metric::new("slow", "Slow queries", "total", get("Slow_queries")),
        Metric::new("rowsRead", "Rows read", "total", get("Innodb_rows_read")),
        Metric::new("waiting", "Waiting for a row lock", "count", get("Innodb_row_lock_current_waits")),
    ];
    out.push(match (get("Innodb_buffer_pool_read_requests"), get("Innodb_buffer_pool_reads")) {
        (Some(all), Some(disk)) if all > 0.0 => Metric::new("cacheHit", "Cache hit ratio", "percent", Some((1.0 - disk / all) * 100.0)),
        _ => Metric::missing("cacheHit", "Cache hit ratio", "percent", "No reads were counted yet."),
    });
    let max = s.fetch("SELECT @@max_connections", &[]).await?;
    out.push(Metric::new("maxConnections", "Connection limit", "count", max.first().and_then(|r| num(r, 0))));
    let size = s
        .fetch("SELECT CAST(SUM(data_length + index_length) AS CHAR) FROM information_schema.tables WHERE table_schema = DATABASE()", &[])
        .await?;
    out.push(match size.first().and_then(|r| num(r, 0)) {
        Some(b) => Metric::new("databaseSize", "Database size", "bytes", Some(b)),
        None => Metric::missing("databaseSize", "Database size", "bytes", "Choose a database in the connection profile to see its size."),
    });
    Ok(out)
}

pub async fn report(s: &mut dyn Session, name: &str) -> Result<Grid> {
    let (_, maria) = version(s).await?;
    let (sql, note) = match name {
        "sessions" | "longRunning" => {
            let only = if name == "longRunning" { " AND command <> 'Sleep' AND time > 5" } else { "" };
            (
                format!("SELECT CAST(id AS CHAR) AS pid, user, db AS `database`, host AS client, command, state, CAST(time AS CHAR) AS seconds, LEFT(info, 2000) AS query FROM information_schema.processlist WHERE id <> CONNECTION_ID(){only} ORDER BY command = 'Sleep', time DESC"),
                "Without the PROCESS privilege you see only your own sessions.",
            )
        }
        "tableSizes" => (
            "SELECT table_schema AS `schema`, table_name AS `table`, CAST(table_rows AS CHAR) AS estimated_rows, CAST(data_length + index_length AS CHAR) AS total_bytes, CAST(data_length AS CHAR) AS table_bytes, CAST(index_length AS CHAR) AS index_bytes, engine FROM information_schema.tables WHERE table_type = 'BASE TABLE' AND table_schema NOT IN ('mysql','sys','information_schema','performance_schema') ORDER BY data_length + index_length DESC LIMIT 500".into(),
            "Row counts are estimates of the storage engine.",
        ),
        "locks" if !maria => (
            "SELECT CAST(t.processlist_id AS CHAR) AS pid, l.object_schema AS `schema`, l.object_name AS `table`, l.lock_type, l.lock_mode AS mode, l.lock_status AS status FROM performance_schema.data_locks l LEFT JOIN performance_schema.threads t ON t.thread_id = l.thread_id".into(),
            "Locks of InnoDB transactions.",
        ),
        "users" => (if maria {
            "SELECT user, host, JSON_VALUE(priv, '$.plugin') AS login_method, IF(JSON_VALUE(priv, '$.account_locked') = 'true', 'Y', 'N') AS locked, IF(JSON_VALUE(priv, '$.is_role') = 'true', 'Y', 'N') AS is_role FROM mysql.global_priv ORDER BY 1, 2"
        } else {
            "SELECT user, host, plugin AS login_method, account_locked AS locked FROM mysql.user ORDER BY 1, 2"
        }.to_string(), "Reading this list needs access to the mysql database."),
        "grants" => ("SHOW GRANTS".into(), "Privileges of the user you are connected as."),
        "slowQueries" => (
            "SELECT schema_name AS `schema`, CAST(count_star AS CHAR) AS calls, CAST(ROUND(sum_timer_wait / 1e9, 1) AS CHAR) AS total_ms, CAST(ROUND(avg_timer_wait / 1e9, 2) AS CHAR) AS mean_ms, CAST(ROUND(max_timer_wait / 1e9, 1) AS CHAR) AS max_ms, CAST(sum_rows_examined AS CHAR) AS rows_examined, CAST(sum_rows_sent AS CHAR) AS rows_sent, digest_text AS query FROM performance_schema.events_statements_summary_by_digest ORDER BY sum_timer_wait DESC LIMIT 100".into(),
            "Measured by performance_schema since the server started. It is often off in MariaDB.",
        ),
        "replication" => (if maria { "SHOW ALL REPLICAS STATUS" } else { "SHOW REPLICA STATUS" }.into(), "Empty if this server is not a replica."),
        other => return Err(Error::unsupported(format!("This server has no “{other}” view."))),
    };
    let out = s.run(&sql, 1000).await?;
    let columns = out.columns.into_iter().map(|c| {
        let number = ["bytes", "seconds", "_ms", "rows", "calls", "pid"].iter().any(|n| c.name.contains(n));
        Column { category: if number { Category::Number } else { c.category }, ..c }
    });
    Ok(Grid { columns: columns.collect(), rows: out.rows, note: Some(note.into()) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_tree_format() {
        let raw = "-> Limit: 5 row(s)  (cost=2.1 rows=5) (actual time=0.03..0.05 rows=5 loops=1)\n    -> Nested loop inner join  (cost=2.1 rows=9)\n        -> Table scan on a  (cost=0.5 rows=3)\n        -> Index lookup on b using k (x=a.x)  (cost=0.3 rows=3)";
        let t = tree(raw).unwrap();
        assert_eq!((t.title.as_str(), t.actual_ms, t.total_cost), ("Limit: 5 row(s)", Some(0.05), Some(2.1)));
        assert_eq!(t.children[0].children.len(), 2);
        assert_eq!(t.children[0].actual_ms, None);
        assert_eq!(super::enum_values("enum('a','b''c')").unwrap(), ["a", "b'c"]);
    }

    #[test]
    fn mariadb_steps() {
        // Shortened output of MariaDB 13.1
        let v: Value = serde_json::from_str(
            r#"{"cost": 10, "r_loops": 1, "r_total_time_ms": 77.0, "nested_loop": [{"read_sorted_file": {"r_rows": 9, "filesort": {
                "sort_key": "n.s", "r_loops": 1, "r_total_time_ms": 68.0, "table": {"table_name": "n", "access_type": "ALL", "r_loops": 2,
                "rows": 20, "r_rows": 10, "cost": 9, "r_table_time_ms": 16.0, "r_other_time_ms": 50.0, "r_engine_stats": {"pages_accessed": 8},
                "filtered": 100, "r_filtered": 50, "used_key_parts": ["a", "b"]}}}}]}"#,
        )
        .unwrap();
        let root = maria_step("query_block", v.as_object().unwrap());
        let sort = &root.children[0].children[0].children[0];
        let table = &sort.children[0];
        assert_eq!((root.title.as_str(), root.actual_ms, root.total_cost), ("Query block", Some(77.0), Some(10.0)));
        assert_eq!((root.children[0].title.as_str(), root.children[0].actual_ms), ("Nested loop", Some(68.0)));
        assert_eq!((sort.actual_ms, sort.total_cost), (Some(68.0), Some(9.0)));
        assert_eq!((table.target.as_deref(), table.join_type.as_deref(), table.actual_ms), (Some("n"), Some("ALL"), Some(33.0)));
        assert_eq!((table.estimated_rows, table.actual_rows, table.loops), (Some(20.0), Some(5.0), Some(2.0)));
        assert!(table.details.contains(&("used key parts".into(), "a, b".into())));
        // This sort reports only its own time.
        let v: Value =
            serde_json::from_str(r#"{"r_loops": 1, "r_total_time_ms": 0.5, "table": {"r_loops": 1, "r_table_time_ms": 2.0}}"#).unwrap();
        assert_eq!(maria_step("filesort", v.as_object().unwrap()).actual_ms, Some(2.5));
        let v: Value = serde_json::from_str(r#"{"table": {"message": "No tables used"}}"#).unwrap();
        let root = maria_step("query_block", v.as_object().unwrap());
        assert_eq!((root.children[0].title.as_str(), root.actual_ms), ("No tables used", None));
    }
}
