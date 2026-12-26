use super::session::category_of;
use crate::{
    adapter::*,
    error::{Error, Kind, Result},
    model::*,
    pg::introspect::{num, opt, text},
    sql::{self, ident, lex},
};

const E: Engine = Engine::Sqlite;

pub async fn info(s: &mut dyn Session) -> Result<ServerInfo> {
    let r = s.fetch("SELECT sqlite_version(), (SELECT journal_mode FROM pragma_journal_mode), (SELECT file FROM pragma_database_list WHERE name = 'main'), (SELECT query_only FROM pragma_query_only)", &[]).await?;
    let r = r.first().ok_or_else(|| Error::internal("No version"))?;
    use ObjectKind::*;
    Ok(ServerInfo {
        engine: E,
        version: text(r, 0),
        user: None,
        database: opt(r, 2),
        default_schema: Some("main".into()),
        encrypted: None,
        read_only: text(r, 3) == "1",
        superuser: None,
        notes: vec![],
        capabilities: Capabilities {
            sql: true,
            object_kinds: vec![Table, View, Index, Trigger],
            edit_data: true,
            transactions: true,
            transactional_ddl: true,
            savepoints: true,
            explain: true,
            monitoring: true,
            backup: true,
            ..Default::default()
        },
    })
}

pub async fn schemas(s: &mut dyn Session) -> Result<Vec<SchemaInfo>> {
    let rows = s.fetch("SELECT name FROM pragma_database_list WHERE name <> 'temp' ORDER BY seq", &[]).await?;
    Ok(rows.iter().map(|r| SchemaInfo { name: text(r, 0), system: false, owner: None }).collect())
}

pub async fn objects(s: &mut dyn Session, schema: &str, kind: ObjectKind, needle: &str) -> Result<Vec<ObjectInfo>> {
    let t = match kind {
        ObjectKind::Table => "table",
        ObjectKind::View => "view",
        ObjectKind::Index => "index",
        ObjectKind::Trigger => "trigger",
        _ => return Ok(vec![]),
    };
    let sql = format!(
        "SELECT name, CASE WHEN type IN ('index','trigger') THEN 'on ' || tbl_name WHEN sql LIKE 'CREATE VIRTUAL%' THEN 'virtual' END
         FROM {}.sqlite_master WHERE type = ?1 AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND instr(lower(name), lower(?2)) > 0 ORDER BY name",
        ident(E, schema)
    );
    let rows = s.fetch(&sql, &[t.into(), needle.into()]).await?;
    Ok(rows.iter().map(|r| ObjectInfo { kind, schema: schema.into(), name: text(r, 0), id: None, detail: opt(r, 1) }).collect())
}

/// CHECK constraints exist only in the stored statement.
fn checks(sql: &str) -> Vec<CheckDef> {
    let toks: Vec<_> = lex::tokens(E, sql).into_iter().filter(|t| !matches!(t.kind, lex::Tok::Space | lex::Tok::Comment)).collect();
    let word = |n: usize| &sql[toks[n].start..toks[n].end];
    let mut out = Vec::new();
    for n in 0..toks.len() {
        if toks[n].kind != lex::Tok::Word || !word(n).eq_ignore_ascii_case("check") || n + 1 >= toks.len() || word(n + 1) != "(" {
            continue;
        }
        let mut depth = 0;
        let Some(end) = (n + 1..toks.len()).find(|&m| {
            depth += match word(m) {
                "(" => 1,
                ")" => -1,
                _ => 0,
            };
            depth == 0
        }) else {
            break;
        };
        let name = (n >= 2 && word(n - 2).eq_ignore_ascii_case("constraint"))
            .then(|| word(n - 1).trim_matches(['"', '`', '[', ']']).replace("\"\"", "\""));
        out.push(CheckDef { name, expression: sql[toks[n + 1].end..toks[end].start].trim().into() });
    }
    out
}

pub async fn tables(s: &mut dyn Session, schema: &str, only: Option<&str>) -> Result<Vec<TableDetail>> {
    let q = ident(E, schema);
    let list = s
        .fetch(
            &format!("SELECT name, type, sql FROM {q}.sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND (?1 IS NULL OR name = ?1) ORDER BY name"),
            &[only.into()],
        )
        .await?;
    let mut out = Vec::new();
    for r in &list {
        let (name, kind, sql) = (text(r, 0), text(r, 1), text(r, 2));
        let virtual_table = sql.to_uppercase().starts_with("CREATE VIRTUAL");
        let mut t = TableDetail {
            schema: schema.into(),
            name: name.clone(),
            kind: if virtual_table { "virtualTable".into() } else { kind.clone() },
            definition: Some(sql.clone()),
            ..Default::default()
        };
        let p: [Param; 2] = [name.as_str().into(), schema.into()];
        let cols = s
            .fetch(
                "SELECT name, type, \"notnull\", dflt_value, pk, hidden FROM pragma_table_xinfo(?1, ?2) WHERE hidden <> 1 ORDER BY cid",
                &p,
            )
            .await?;
        let mut pk: Vec<(i64, String)> = Vec::new();
        for c in &cols {
            let n: i64 = num(c, 4).unwrap_or(0);
            if n > 0 {
                pk.push((n, text(c, 0)));
            }
            let type_name = text(c, 1);
            t.columns.push(ColumnDef {
                name: text(c, 0),
                category: Some(category_of(&type_name)),
                type_name,
                nullable: num::<i64>(c, 2) == Some(0),
                default: opt(c, 3),
                generated: matches!(num::<i64>(c, 5), Some(2 | 3)).then(|| "generated".into()),
                ..Default::default()
            });
        }
        pk.sort();
        if !pk.is_empty() {
            t.primary_key = Some(KeyDef { name: None, columns: pk.into_iter().map(|p| p.1).collect() });
        }
        if kind == "table" {
            for r in &s
                .fetch(
                    "SELECT id, \"table\", \"from\", \"to\", on_update, on_delete FROM pragma_foreign_key_list(?1, ?2) ORDER BY id, seq",
                    &p,
                )
                .await?
            {
                let id: usize = num(r, 0).unwrap_or(0);
                while t.foreign_keys.len() <= id {
                    t.foreign_keys.push(FkDef::default());
                }
                let k = &mut t.foreign_keys[id];
                let action = |v: String| (v != "NO ACTION").then_some(v);
                k.ref_schema = schema.into();
                k.ref_table = text(r, 1);
                k.columns.push(text(r, 2));
                k.ref_columns.extend(opt(r, 3));
                (k.on_update, k.on_delete) = (action(text(r, 4)), action(text(r, 5)));
            }
            let rows = s
                .fetch(
                    &format!(
                        "SELECT l.name, l.\"unique\", l.origin, (SELECT json_group_array(coalesce(name, '(expression)')) FROM pragma_index_info(l.name, ?2)), m.sql, l.partial
                         FROM pragma_index_list(?1, ?2) l LEFT JOIN {q}.sqlite_master m ON m.type = 'index' AND m.name = l.name ORDER BY l.name"
                    ),
                    &p,
                )
                .await?;
            for r in &rows {
                let columns: Vec<String> = serde_json::from_str(&text(r, 3)).unwrap_or_default();
                let (origin, unique) = (text(r, 2), text(r, 1) == "1");
                if origin == "u" {
                    t.uniques.push(KeyDef { name: None, columns: columns.clone() });
                }
                t.indexes.push(IndexDef {
                    name: text(r, 0),
                    unique,
                    constraint: origin != "c",
                    columns,
                    definition: text(r, 4),
                    ..Default::default()
                });
            }
            t.checks = checks(&sql);
            if !virtual_table {
                // The hidden row number identifies every row, unless the table was made without one.
                let taken = |n: &str| t.columns.iter().any(|c| c.name.eq_ignore_ascii_case(n));
                let without = s.fetch("SELECT wr FROM pragma_table_list WHERE name = ?1 AND schema = ?2", &p).await?;
                let has_rowid = without.first().map(|r| text(r, 0)).as_deref() == Some("0");
                if has_rowid && let Some(alias) = ["rowid", "_rowid_", "oid"].into_iter().find(|a| !taken(a)) {
                    t.row_key = RowKey { kind: Some("rowid"), columns: vec![alias.into()] };
                }
            }
        }
        for r in &s
            .fetch(&format!("SELECT name, sql FROM {q}.sqlite_master WHERE type = 'trigger' AND tbl_name = ?1 ORDER BY name"), &p[..1])
            .await?
        {
            t.triggers.push(NamedDef { name: text(r, 0), definition: text(r, 1) });
        }
        t.pick_row_key();
        out.push(t);
    }
    // `REFERENCES t` without columns means the primary key of t.
    let keys: std::collections::HashMap<String, Vec<String>> =
        out.iter().filter_map(|t| Some((t.name.clone(), t.primary_key.as_ref()?.columns.clone()))).collect();
    for t in &mut out {
        for k in t.foreign_keys.iter_mut().filter(|k| k.ref_columns.is_empty()) {
            k.ref_columns = match keys.get(&k.ref_table) {
                Some(c) => c.clone(),
                None => {
                    let r = s
                        .fetch(
                            "SELECT name FROM pragma_table_info(?1, ?2) WHERE pk > 0 ORDER BY pk",
                            &[k.ref_table.as_str().into(), schema.into()],
                        )
                        .await?;
                    r.iter().map(|r| text(r, 0)).collect()
                }
            };
        }
    }
    Ok(out)
}

pub async fn definition(s: &mut dyn Session, o: &ObjectInfo) -> Result<String> {
    if o.kind == ObjectKind::Table {
        let t = tables(s, &o.schema, Some(&o.name)).await?.pop();
        return t
            .map(|t| crate::ddl::create_script(E, &t))
            .ok_or_else(|| Error::new(Kind::NotFound, format!("{} does not exist.", o.name)));
    }
    let r = s.fetch(&format!("SELECT sql FROM {}.sqlite_master WHERE name = ?1", ident(E, &o.schema)), &[o.name.as_str().into()]).await?;
    match r.first() {
        Some(r) => Ok(opt(r, 0).map_or("-- SQLite created this index for a constraint.".into(), |s| format!("{s};"))),
        None => Err(Error::new(Kind::NotFound, format!("{} does not exist.", o.name))),
    }
}

pub async fn explain(s: &mut dyn Session, sql_text: &str, analyze: bool) -> Result<Plan> {
    if analyze {
        return Err(Error::unsupported("SQLite shows its plan, but cannot measure the steps."));
    }
    let list = sql::split(E, sql_text);
    let [st] = list.as_slice() else { return Err(Error::invalid("Select exactly one statement to explain.")) };
    let out = s.run(&format!("EXPLAIN QUERY PLAN {}", st.text), 1000).await?;
    let steps: Vec<(i64, i64, String)> = out.rows.iter().map(|r| (num(r, 0).unwrap_or(0), num(r, 1).unwrap_or(0), text(r, 3))).collect();
    fn build(steps: &[(i64, i64, String)], parent: i64) -> Vec<PlanNode> {
        steps
            .iter()
            .filter(|s| s.1 == parent && s.0 != parent)
            .map(|s| PlanNode { title: s.2.clone(), children: build(steps, s.0), ..Default::default() })
            .collect()
    }
    let raw = steps.iter().map(|s| s.2.clone()).collect::<Vec<_>>().join("\n");
    let children = build(&steps, 0);
    Ok(Plan {
        root: Some(PlanNode { title: "Query".into(), children, ..Default::default() }),
        raw,
        notes: vec!["The steps SQLite would take. It reports no costs or row counts, and the statement was not run.".into()],
        ..Default::default()
    })
}

pub async fn metrics(s: &mut dyn Session) -> Result<Vec<Metric>> {
    let r = s
        .fetch("SELECT (SELECT page_count FROM pragma_page_count), (SELECT page_size FROM pragma_page_size), (SELECT freelist_count FROM pragma_freelist_count)", &[])
        .await?;
    let r = r.first().ok_or_else(|| Error::internal("No values"))?;
    let (pages, size, free) = (num::<f64>(r, 0), num::<f64>(r, 1), num::<f64>(r, 2));
    let times = |a: Option<f64>, b: Option<f64>| a.zip(b).map(|(a, b)| a * b);
    Ok(vec![
        Metric::new("databaseSize", "Database size", "bytes", times(pages, size)),
        Metric::new("freeSpace", "Unused space in the file", "bytes", times(free, size)),
        Metric::new("pages", "Pages", "count", pages),
        Metric::missing("connections", "Connections", "count", "SQLite has no server that counts connections."),
    ])
}

pub async fn report(s: &mut dyn Session, name: &str) -> Result<Grid> {
    let (sql, note) = match name {
        "tableSizes" => (
            "SELECT m.name AS \"table\", (SELECT count(*) FROM pragma_table_info(m.name)) AS columns, (SELECT count(*) FROM pragma_index_list(m.name)) AS indexes FROM sqlite_master m WHERE m.type = 'table' AND m.name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY 1",
            "This build of SQLite does not report the size of single tables.",
        ),
        "settings" => (
            "SELECT 'journal_mode' AS setting, journal_mode AS value FROM pragma_journal_mode UNION ALL SELECT 'encoding', encoding FROM pragma_encoding
             UNION ALL SELECT 'auto_vacuum', auto_vacuum FROM pragma_auto_vacuum UNION ALL SELECT 'user_version', user_version FROM pragma_user_version
             UNION ALL SELECT 'application_id', application_id FROM pragma_application_id",
            "Settings stored in the database file.",
        ),
        "integrity" => ("SELECT integrity_check AS result FROM pragma_integrity_check(100)", "“ok” means that no damage was found."),
        other => return Err(Error::unsupported(format!("SQLite has no “{other}” view."))),
    };
    let out = s.run(sql, 1000).await?;
    Ok(Grid { columns: out.columns, rows: out.rows, note: Some(note.into()) })
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_checks_in_the_statement() {
        let c = super::checks("create table t (a int check (a > (1)), b text, constraint \"my c\" check (b <> ')'), checks int)");
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].expression.as_str(), c[1].name.as_deref(), c[1].expression.as_str()), ("a > (1)", Some("my c"), "b <> ')'"));
    }
}
