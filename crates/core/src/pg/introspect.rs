use crate::{
    adapter::*,
    error::{Error, Kind, Result},
    model::*,
    sql::{ident, qualified},
};
use serde::de::DeserializeOwned;

use super::session::category_of;

const E: Engine = Engine::Postgres;

pub fn text(r: &Row, n: usize) -> String {
    r.get(n).and_then(Cell::text).unwrap_or_default().to_string()
}
pub fn opt(r: &Row, n: usize) -> Option<String> {
    r.get(n).and_then(Cell::text).map(Into::into)
}
pub fn yes(r: &Row, n: usize) -> bool {
    r.get(n).and_then(Cell::text) == Some("true")
}
pub fn num<T: std::str::FromStr>(r: &Row, n: usize) -> Option<T> {
    r.get(n)?.text()?.parse().ok()
}
fn json<T: DeserializeOwned + Default>(r: &Row, n: usize) -> T {
    r.get(n).and_then(Cell::text).and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default()
}

pub async fn info(s: &mut dyn Session) -> Result<ServerInfo> {
    let r = s
        .fetch(
            "SELECT current_setting('server_version'), current_user::text, current_database()::text, current_schema()::text,
                    current_setting('is_superuser'), current_setting('default_transaction_read_only'), version(),
                    current_setting('server_version_num'), pg_is_in_recovery()::text",
            &[],
        )
        .await?;
    let r = r.first().ok_or_else(|| Error::internal("The server did not describe itself."))?;
    let encrypted = s
        .fetch("SELECT ssl::text FROM pg_stat_ssl WHERE pid = pg_backend_pid()", &[])
        .await
        .ok()
        .and_then(|r| r.first().map(|r| yes(r, 0)));
    let mut notes = Vec::new();
    let version: u32 = num(r, 7).unwrap_or(0);
    if version < 140_000 {
        notes.push("BakuDB is tested with PostgreSQL 14 and later. Some views may not work with this version.".into());
    }
    if yes(r, 8) {
        notes.push("This server is a read-only replica.".into());
    }
    // Transaction poolers hand each transaction to another server process, so a session setting does not stay.
    let probe = s.exec("SET SESSION application_name = 'BakuDB'", &[]).await;
    let kept = s.fetch("SELECT current_setting('application_name')", &[]).await?;
    if probe.is_err() || kept.first().is_none_or(|r| text(r, 0) != "BakuDB") {
        notes.push("This looks like a transaction pooler. Session settings, temporary tables and prepared statements may not last between statements.".into());
    }
    let settings = s
        .fetch(
            "SELECT name FROM pg_settings WHERE name LIKE 'rds.%' OR name LIKE 'neon.%' OR name LIKE 'supautils.%' OR name LIKE 'cloudsql.%' OR name LIKE 'azure.%'",
            &[],
        )
        .await
        .unwrap_or_default();
    for (prefix, name) in
        [("rds.", "Amazon RDS"), ("neon.", "Neon"), ("supautils.", "Supabase"), ("cloudsql.", "Google Cloud SQL"), ("azure.", "Azure")]
    {
        if settings.iter().any(|r| text(r, 0).starts_with(prefix)) {
            notes.push(format!("Managed by {name}. Some administration commands are reserved for the provider."));
            break;
        }
    }
    use ObjectKind::*;
    Ok(ServerInfo {
        engine: E,
        version: text(r, 0),
        user: opt(r, 1),
        database: opt(r, 2),
        default_schema: opt(r, 3),
        superuser: Some(text(r, 4) == "on"),
        read_only: text(r, 5) == "on",
        encrypted,
        notes,
        capabilities: Capabilities {
            sql: true,
            databases: true,
            schemas: true,
            object_kinds: vec![Table, View, MaterializedView, Function, Procedure, Sequence, Type, Trigger, Index, Extension],
            edit_data: true,
            transactions: true,
            transactional_ddl: true,
            savepoints: true,
            isolation_levels: vec!["READ COMMITTED", "REPEATABLE READ", "SERIALIZABLE"],
            explain: true,
            explain_analyze: true,
            monitoring: true,
            sessions: true,
            slow_queries: true,
            roles: true,
            manage_roles: true,
            create_schema: true,
            alter_column: true,
            alter_constraints: true,
            comments: true,
            backup: true,
        },
    })
}

pub async fn databases(s: &mut dyn Session) -> Result<Vec<String>> {
    let rows = s
        .fetch(
            "SELECT datname::text FROM pg_database WHERE datallowconn AND NOT datistemplate AND has_database_privilege(oid, 'CONNECT') ORDER BY 1",
            &[],
        )
        .await?;
    Ok(rows.iter().map(|r| text(r, 0)).collect())
}

pub async fn schemas(s: &mut dyn Session) -> Result<Vec<SchemaInfo>> {
    let rows = s
        .fetch(
            "SELECT nspname::text, (nspname LIKE 'pg\\_%' OR nspname = 'information_schema')::text, pg_get_userbyid(nspowner)::text
             FROM pg_namespace WHERE nspname !~ '^pg_(toast|temp)' AND has_schema_privilege(oid, 'USAGE') ORDER BY 2, nspname <> 'public', 1",
            &[],
        )
        .await?;
    Ok(rows.iter().map(|r| SchemaInfo { name: text(r, 0), system: yes(r, 1), owner: opt(r, 2) }).collect())
}

/// Columns: schema, name, id, detail
fn listing(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Table => {
            "SELECT n.nspname::text, c.relname::text, c.oid::text, CASE c.relkind WHEN 'p' THEN 'partitioned' WHEN 'f' THEN 'foreign' END
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind IN ('r','p','f')"
        }
        ObjectKind::View => "SELECT n.nspname::text, c.relname::text, c.oid::text, NULL::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind = 'v'",
        ObjectKind::MaterializedView => {
            "SELECT n.nspname::text, c.relname::text, c.oid::text, CASE WHEN NOT c.relispopulated THEN 'not populated' END
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind = 'm'"
        }
        ObjectKind::Sequence => "SELECT n.nspname::text, c.relname::text, c.oid::text, NULL::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind = 'S'",
        ObjectKind::Index => {
            "SELECT n.nspname::text, c.relname::text, c.oid::text, 'on ' || t.relname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
             JOIN pg_index i ON i.indexrelid = c.oid JOIN pg_class t ON t.oid = i.indrelid WHERE c.relkind IN ('i','I')"
        }
        ObjectKind::Function => {
            "SELECT n.nspname::text, c.proname::text, c.oid::text, '(' || pg_get_function_identity_arguments(c.oid) || ')'
             FROM pg_proc c JOIN pg_namespace n ON n.oid = c.pronamespace WHERE c.prokind <> 'p'"
        }
        ObjectKind::Procedure => {
            "SELECT n.nspname::text, c.proname::text, c.oid::text, '(' || pg_get_function_identity_arguments(c.oid) || ')'
             FROM pg_proc c JOIN pg_namespace n ON n.oid = c.pronamespace WHERE c.prokind = 'p'"
        }
        ObjectKind::Trigger => {
            "SELECT n.nspname::text, c.tgname::text, c.oid::text, 'on ' || t.relname FROM pg_trigger c JOIN pg_class t ON t.oid = c.tgrelid
             JOIN pg_namespace n ON n.oid = t.relnamespace WHERE NOT c.tgisinternal"
        }
        ObjectKind::Type => {
            "SELECT n.nspname::text, c.typname::text, c.oid::text, CASE c.typtype WHEN 'e' THEN 'enum' WHEN 'd' THEN 'domain' WHEN 'r' THEN 'range' ELSE 'composite' END
             FROM pg_type c JOIN pg_namespace n ON n.oid = c.typnamespace LEFT JOIN pg_class r ON r.oid = c.typrelid
             WHERE (c.typtype IN ('e','d','r') OR (c.typtype = 'c' AND r.relkind = 'c'))"
        }
        ObjectKind::Extension => {
            "SELECT n.nspname::text, c.extname::text, c.oid::text, c.extversion FROM pg_extension c JOIN pg_namespace n ON n.oid = c.extnamespace WHERE true"
        }
        ObjectKind::Event => "SELECT ''::text, evtname::text, oid::text, evtevent::text FROM pg_event_trigger c CROSS JOIN (SELECT ''::name AS nspname) n WHERE true",
    }
}
fn object(kind: ObjectKind) -> impl Fn(&Row) -> ObjectInfo {
    move |r| ObjectInfo { kind, schema: text(r, 0), name: text(r, 1), id: opt(r, 2), detail: opt(r, 3) }
}

pub async fn objects(s: &mut dyn Session, schema: &str, kind: ObjectKind) -> Result<Vec<ObjectInfo>> {
    let rows = s.fetch(&format!("{} AND n.nspname = $1 ORDER BY 2, 4", listing(kind)), &[schema.into()]).await?;
    Ok(rows.iter().map(object(kind)).collect())
}

pub async fn search(s: &mut dyn Session, needle: &str, limit: usize) -> Result<Vec<ObjectInfo>> {
    use ObjectKind::*;
    let mut out = Vec::new();
    for kind in [Table, View, MaterializedView, Function, Procedure, Sequence, Type, Index] {
        let name = listing(kind).split(", ").nth(1).and_then(|n| n.strip_suffix("::text")).unwrap_or("c.relname");
        let sql = format!(
            "{} AND n.nspname !~ '^pg_|^information_schema$' AND strpos(lower({name}), lower($1)) > 0 ORDER BY length({name}), 2 LIMIT {}",
            listing(kind),
            limit.saturating_sub(out.len())
        );
        out.extend(s.fetch(&sql, &[needle.into()]).await?.iter().map(object(kind)));
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

pub async fn tables(s: &mut dyn Session, schema: &str, only: Option<&str>) -> Result<Vec<TableDetail>> {
    let p: [Param; 2] = [schema.into(), only.into()];
    let filter = "n.nspname = $1 AND ($2::text IS NULL OR c.relname = $2::text)";
    let rows = s
        .fetch(
            &format!(
                "SELECT c.oid::text, c.relname::text, c.relkind::text, obj_description(c.oid, 'pg_class'), pg_get_userbyid(c.relowner)::text,
                        CASE WHEN c.reltuples >= 0 THEN c.reltuples::bigint::text END,
                        CASE WHEN c.relkind IN ('r','m','p') THEN pg_total_relation_size(c.oid)::text END,
                        CASE WHEN c.relkind IN ('v','m') THEN pg_get_viewdef(c.oid, true) END,
                        (SELECT x.extname::text FROM pg_depend d JOIN pg_extension x ON x.oid = d.refobjid
                         WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.refclassid = 'pg_extension'::regclass AND d.deptype = 'e')
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
                 WHERE c.relkind IN ('r','p','f','v','m') AND {filter} ORDER BY c.relname"
            ),
            &p,
        )
        .await?;
    let mut out: Vec<(String, TableDetail)> = rows
        .iter()
        .map(|r| {
            let kind = match text(r, 2).as_str() {
                "p" => "partitionedTable",
                "f" => "foreignTable",
                "v" => "view",
                "m" => "materializedView",
                _ => "table",
            };
            let t = TableDetail {
                schema: schema.into(),
                name: text(r, 1),
                kind: kind.into(),
                comment: opt(r, 3),
                owner: opt(r, 4),
                estimated_rows: num(r, 5),
                size_bytes: num(r, 6),
                definition: opt(r, 7),
                extension: opt(r, 8),
                ..Default::default()
            };
            (text(r, 0), t)
        })
        .collect();
    if out.is_empty() {
        return Ok(vec![]);
    }
    let index: std::collections::HashMap<String, usize> = out.iter().enumerate().map(|(n, (oid, _))| (oid.clone(), n)).collect();

    let columns = s
        .fetch(
            &format!(
                "SELECT c.oid::text, a.attname::text, format_type(a.atttypid, a.atttypmod), (NOT a.attnotnull)::text,
                        CASE WHEN a.attgenerated = '' THEN pg_get_expr(d.adbin, d.adrelid) END,
                        CASE a.attidentity WHEN 'a' THEN 'always' WHEN 'd' THEN 'by default' END,
                        CASE WHEN a.attgenerated <> '' THEN pg_get_expr(d.adbin, d.adrelid) END, col_description(c.oid, a.attnum),
                        CASE WHEN t.typtype = 'e' THEN (SELECT json_agg(e.enumlabel ORDER BY e.enumsortorder)::text FROM pg_enum e WHERE e.enumtypid = t.oid) END,
                        CASE WHEN t.typtype = 'd' THEN format_type(t.typbasetype, t.typtypmod) END
                 FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace
                 JOIN pg_type t ON t.oid = a.atttypid LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
                 WHERE a.attnum > 0 AND NOT a.attisdropped AND c.relkind IN ('r','p','f','v','m') AND {filter} ORDER BY c.oid, a.attnum"
            ),
            &p,
        )
        .await?;
    for r in &columns {
        let Some(&n) = index.get(&text(r, 0)) else { continue };
        let type_name = text(r, 2);
        let enum_values: Option<Vec<String>> = opt(r, 8).and_then(|j| serde_json::from_str(&j).ok());
        let category = if enum_values.is_some() { Category::Enum } else { category_of(opt(r, 9).as_deref().unwrap_or(&type_name)) };
        out[n].1.columns.push(ColumnDef {
            name: text(r, 1),
            type_name,
            category: Some(category),
            nullable: yes(r, 3),
            default: opt(r, 4),
            identity: opt(r, 5),
            generated: opt(r, 6),
            comment: opt(r, 7),
            enum_values,
        });
    }

    let names = |array: &str, rel: &str| {
        format!(
            "(SELECT json_agg(a.attname ORDER BY u.pos)::text FROM unnest({array}) WITH ORDINALITY u(num, pos) JOIN pg_attribute a ON a.attrelid = {rel} AND a.attnum = u.num)"
        )
    };
    let action = |c: &str| {
        format!("CASE {c} WHEN 'r' THEN 'RESTRICT' WHEN 'c' THEN 'CASCADE' WHEN 'n' THEN 'SET NULL' WHEN 'd' THEN 'SET DEFAULT' END")
    };
    // Not-null constraints are listed since version 18. The columns already say so.
    let constraints = s
        .fetch(
            &format!(
                "SELECT c.oid::text, k.contype::text, k.conname::text, {}, fn.nspname::text, f.relname::text, {}, {}, {},
                        pg_get_expr(k.conbin, k.conrelid), pg_get_constraintdef(k.oid)
                 FROM pg_constraint k JOIN pg_class c ON c.oid = k.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace
                 LEFT JOIN pg_class f ON f.oid = k.confrelid LEFT JOIN pg_namespace fn ON fn.oid = f.relnamespace
                 WHERE k.contype NOT IN ('n','t') AND {filter} ORDER BY k.conname",
                names("k.conkey", "k.conrelid"),
                names("k.confkey", "k.confrelid"),
                action("k.confupdtype"),
                action("k.confdeltype"),
            ),
            &p,
        )
        .await?;
    for r in &constraints {
        let Some(&n) = index.get(&text(r, 0)) else { continue };
        let t = &mut out[n].1;
        let (name, columns) = (opt(r, 2), json::<Vec<String>>(r, 3));
        match text(r, 1).as_str() {
            "p" => t.primary_key = Some(KeyDef { name, columns }),
            "u" => t.uniques.push(KeyDef { name, columns }),
            "c" => t.checks.push(CheckDef { name, expression: text(r, 9) }),
            "f" => t.foreign_keys.push(FkDef {
                name,
                columns,
                ref_schema: text(r, 4),
                ref_table: text(r, 5),
                ref_columns: json(r, 6),
                on_update: opt(r, 7),
                on_delete: opt(r, 8),
            }),
            _ => t.other_constraints.push(NamedDef { name: name.unwrap_or_default(), definition: text(r, 10) }),
        }
    }

    let indexes = s
        .fetch(
            &format!(
                "SELECT c.oid::text, i.relname::text, x.indisunique::text,
                        EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = x.indexrelid AND k.contype IN ('p','u','x'))::text, m.amname::text,
                        (SELECT json_agg(pg_get_indexdef(x.indexrelid, g, true) ORDER BY g)::text FROM generate_series(1, x.indnkeyatts) g),
                        pg_get_indexdef(x.indexrelid), pg_relation_size(x.indexrelid)::text, st.idx_scan::text
                 FROM pg_index x JOIN pg_class i ON i.oid = x.indexrelid JOIN pg_class c ON c.oid = x.indrelid
                 JOIN pg_namespace n ON n.oid = c.relnamespace JOIN pg_am m ON m.oid = i.relam
                 LEFT JOIN pg_stat_all_indexes st ON st.indexrelid = x.indexrelid
                 WHERE {filter} ORDER BY x.indisprimary DESC, i.relname"
            ),
            &p,
        )
        .await?;
    for r in &indexes {
        let Some(&n) = index.get(&text(r, 0)) else { continue };
        out[n].1.indexes.push(IndexDef {
            name: text(r, 1),
            unique: yes(r, 2),
            constraint: yes(r, 3),
            method: opt(r, 4),
            columns: json(r, 5),
            definition: text(r, 6),
            size_bytes: num(r, 7),
            scans: num(r, 8),
        });
    }

    let triggers = s
        .fetch(
            &format!(
                "SELECT c.oid::text, t.tgname::text, pg_get_triggerdef(t.oid, true) FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid
                 JOIN pg_namespace n ON n.oid = c.relnamespace WHERE NOT t.tgisinternal AND {filter} ORDER BY t.tgname"
            ),
            &p,
        )
        .await?;
    for r in &triggers {
        if let Some(&n) = index.get(&text(r, 0)) {
            out[n].1.triggers.push(NamedDef { name: text(r, 1), definition: text(r, 2) });
        }
    }
    Ok(out
        .into_iter()
        .map(|(_, mut t)| {
            t.pick_row_key();
            t
        })
        .collect())
}

pub async fn definition(s: &mut dyn Session, o: &ObjectInfo) -> Result<String> {
    let id: Param = o.id.as_deref().into();
    let name = qualified(E, &o.schema, &o.name);
    let one = |rows: Vec<Row>| {
        rows.first().and_then(|r| opt(r, 0)).ok_or_else(|| Error::new(Kind::NotFound, format!("{name} does not exist any more.")))
    };
    let sql = match o.kind {
        ObjectKind::Table | ObjectKind::View | ObjectKind::MaterializedView => {
            let t = tables(s, &o.schema, Some(&o.name)).await?.pop().ok_or_else(|| Error::new(Kind::NotFound, format!("{name} does not exist any more.")))?;
            return Ok(crate::ddl::create_script(E, &t));
        }
        ObjectKind::Function | ObjectKind::Procedure => "SELECT CASE WHEN prokind = 'a' THEN '-- Aggregate functions have no stored source.' ELSE pg_get_functiondef(oid) END FROM pg_proc WHERE oid = $1::oid",
        ObjectKind::Trigger => "SELECT pg_get_triggerdef(oid, true) || ';' FROM pg_trigger WHERE oid = $1::oid",
        ObjectKind::Index => "SELECT pg_get_indexdef($1::oid) || ';'",
        ObjectKind::Extension => "SELECT format('CREATE EXTENSION %I WITH SCHEMA %I VERSION %L;', e.extname, n.nspname, e.extversion) FROM pg_extension e JOIN pg_namespace n ON n.oid = e.extnamespace WHERE e.oid = $1::oid",
        ObjectKind::Sequence => {
            "SELECT format('CREATE SEQUENCE %I.%I AS %s START WITH %s INCREMENT BY %s MINVALUE %s MAXVALUE %s CACHE %s%s;', n.nspname, c.relname,
                    format_type(q.seqtypid, NULL), q.seqstart, q.seqincrement, q.seqmin, q.seqmax, q.seqcache, CASE WHEN q.seqcycle THEN ' CYCLE' ELSE '' END)
             FROM pg_sequence q JOIN pg_class c ON c.oid = q.seqrelid JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.oid = $1::oid"
        }
        ObjectKind::Type => {
            "SELECT CASE t.typtype
                WHEN 'e' THEN format('CREATE TYPE %I.%I AS ENUM (%s);', n.nspname, t.typname, (SELECT string_agg(quote_literal(enumlabel), ', ' ORDER BY enumsortorder) FROM pg_enum WHERE enumtypid = t.oid))
                WHEN 'd' THEN format('CREATE DOMAIN %I.%I AS %s%s%s%s;', n.nspname, t.typname, format_type(t.typbasetype, t.typtypmod),
                    coalesce(' DEFAULT ' || t.typdefault, ''), CASE WHEN t.typnotnull THEN ' NOT NULL' ELSE '' END,
                    coalesce((SELECT string_agg(' CONSTRAINT ' || quote_ident(conname) || ' ' || pg_get_constraintdef(oid), '') FROM pg_constraint WHERE contypid = t.oid AND contype = 'c'), ''))
                WHEN 'c' THEN format('CREATE TYPE %I.%I AS (%s);', n.nspname, t.typname, (SELECT string_agg(format('%I %s', attname, format_type(atttypid, atttypmod)), ', ' ORDER BY attnum) FROM pg_attribute WHERE attrelid = t.typrelid AND attnum > 0 AND NOT attisdropped))
                ELSE (SELECT format('CREATE TYPE %I.%I AS RANGE (SUBTYPE = %s);', n.nspname, t.typname, format_type(rngsubtype, NULL)) FROM pg_range WHERE rngtypid = t.oid) END
             FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace WHERE t.oid = $1::oid"
        }
        ObjectKind::Event => return Err(Error::unsupported("Event trigger definitions are not available.")),
    };
    let def = one(s.fetch(sql, &[id]).await?)?;
    Ok(if o.kind == ObjectKind::Extension { def.replace(&ident(E, ""), "") } else { def })
}
