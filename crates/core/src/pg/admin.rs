use super::introspect::{num, opt, text};
use crate::{
    adapter::Session,
    error::{Error, Kind, Result},
    model::*,
};

pub async fn metrics(s: &mut dyn Session) -> Result<Vec<Metric>> {
    let mut out = Vec::new();
    // Without pg_monitor, other users' sessions are counted but their state is hidden.
    let r = s
        .fetch(
            "SELECT count(*)::text, count(*) FILTER (WHERE state = 'active')::text, count(*) FILTER (WHERE state = 'idle')::text,
                    count(*) FILTER (WHERE state LIKE 'idle in transaction%')::text, count(*) FILTER (WHERE wait_event_type = 'Lock')::text,
                    count(*) FILTER (WHERE state IS NULL)::text,
                    (extract(epoch FROM max(clock_timestamp() - xact_start)))::text,
                    current_setting('max_connections')
             FROM pg_stat_activity WHERE backend_type = 'client backend'",
            &[],
        )
        .await?;
    let r = r.first().ok_or_else(|| Error::internal("No activity row"))?;
    let hidden = num::<i64>(r, 5).unwrap_or(0) > 0;
    out.push(Metric::new("connections", "Connections", "count", num(r, 0)));
    for (n, key, label) in [
        (1, "active", "Active connections"),
        (2, "idle", "Idle connections"),
        (3, "idleInTransaction", "Idle in transaction"),
        (4, "waiting", "Waiting for a lock"),
    ] {
        out.push(if hidden {
            Metric::missing(key, label, "count", "Your role may not see the state of other users' sessions. It needs pg_monitor.")
        } else {
            Metric::new(key, label, "count", num(r, n))
        });
    }
    out.push(match num::<f64>(r, 6) {
        None if !hidden => Metric::missing("longestTransaction", "Longest transaction", "seconds", "No transaction is open."),
        v => Metric::new("longestTransaction", "Longest transaction", "seconds", v),
    });
    out.push(Metric::new("maxConnections", "Connection limit", "count", num(r, 7)));
    let d = s
        .fetch(
            "SELECT xact_commit::text, xact_rollback::text, tup_returned::text, tup_inserted::text, tup_updated::text, tup_deleted::text,
                    blks_hit::text, blks_read::text, deadlocks::text, temp_bytes::text
             FROM pg_stat_database WHERE datname = current_database()",
            &[],
        )
        .await?;
    if let Some(d) = d.first() {
        for (n, key, label) in [
            (0, "commits", "Commits"),
            (1, "rollbacks", "Rollbacks"),
            (2, "rowsRead", "Rows read"),
            (3, "rowsInserted", "Rows inserted"),
            (4, "rowsUpdated", "Rows updated"),
            (5, "rowsDeleted", "Rows deleted"),
            (8, "deadlocks", "Deadlocks"),
        ] {
            out.push(Metric::new(key, label, "total", num(d, n)));
        }
        let (hit, read): (f64, f64) = (num(d, 6).unwrap_or(0.0), num(d, 7).unwrap_or(0.0));
        out.push(if hit + read > 0.0 {
            Metric::new("cacheHit", "Cache hit ratio", "percent", Some(hit / (hit + read) * 100.0))
        } else {
            Metric::missing("cacheHit", "Cache hit ratio", "percent", "No blocks were read yet.")
        });
    }
    out.push(match s.fetch("SELECT pg_database_size(current_database())::text", &[]).await {
        Ok(r) => Metric::new("databaseSize", "Database size", "bytes", r.first().and_then(|r| num(r, 0))),
        Err(e) => Metric::missing("databaseSize", "Database size", "bytes", e.message),
    });
    Ok(out)
}

const SESSIONS: &str = "SELECT pid::text AS pid, usename::text AS \"user\", datname::text AS database, application_name AS application, host(client_addr) AS client,
    state, wait_event_type || ': ' || wait_event AS waiting_for, round(extract(epoch FROM clock_timestamp() - xact_start)::numeric, 1)::text AS transaction_seconds,
    round(extract(epoch FROM clock_timestamp() - query_start)::numeric, 1)::text AS query_seconds, left(query, 2000) AS query
    FROM pg_stat_activity WHERE backend_type = 'client backend' AND pid <> pg_backend_pid()";

pub async fn report(s: &mut dyn Session, name: &str) -> Result<Grid> {
    let (sql, note): (String, Option<&str>) = match name {
        "sessions" => (format!("{SESSIONS} ORDER BY state = 'active' DESC, xact_start NULLS LAST"), Some("Roles without pg_monitor see only their own queries.")),
        "longRunning" => (
            format!("{SESSIONS} AND state <> 'idle' AND clock_timestamp() - xact_start > interval '5 seconds' ORDER BY xact_start"),
            Some("Transactions open for more than 5 seconds."),
        ),
        "locks" => (
            "SELECT l.pid::text AS pid, a.usename::text AS \"user\", l.locktype AS lock_type, l.mode, l.granted::text AS granted,
                    CASE WHEN l.database = (SELECT oid FROM pg_database WHERE datname = current_database()) THEN l.relation::regclass::text END AS relation,
                    nullif(array_to_string(pg_blocking_pids(l.pid), ', '), '') AS blocked_by, left(a.query, 2000) AS query
             FROM pg_locks l LEFT JOIN pg_stat_activity a ON a.pid = l.pid
             WHERE l.pid <> pg_backend_pid() AND l.locktype <> 'virtualxid' ORDER BY l.granted, l.pid"
                .into(),
            None,
        ),
        "tableSizes" => (
            "SELECT n.nspname::text AS schema, c.relname::text AS \"table\", CASE WHEN c.reltuples >= 0 THEN c.reltuples::bigint::text END AS estimated_rows,
                    pg_total_relation_size(c.oid)::text AS total_bytes, pg_table_size(c.oid)::text AS table_bytes, pg_indexes_size(c.oid)::text AS index_bytes,
                    st.n_dead_tup::text AS dead_rows, to_char(greatest(st.last_vacuum, st.last_autovacuum), 'YYYY-MM-DD HH24:MI') AS last_vacuum
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace LEFT JOIN pg_stat_all_tables st ON st.relid = c.oid
             WHERE c.relkind IN ('r','m') AND n.nspname !~ '^pg_|^information_schema$' ORDER BY pg_total_relation_size(c.oid) DESC LIMIT 500"
                .into(),
            None,
        ),
        "indexSizes" => (
            "SELECT schemaname::text AS schema, relname::text AS \"table\", indexrelname::text AS \"index\", pg_relation_size(indexrelid)::text AS bytes,
                    idx_scan::text AS scans, idx_tup_read::text AS rows_read FROM pg_stat_user_indexes ORDER BY pg_relation_size(indexrelid) DESC LIMIT 500"
                .into(),
            Some("Scans are counted since the statistics were last reset."),
        ),
        "databases" => (
            "SELECT datname::text AS database, pg_get_userbyid(datdba)::text AS owner, pg_encoding_to_char(encoding)::text AS encoding,
                    CASE WHEN has_database_privilege(oid, 'CONNECT') THEN pg_database_size(oid)::text END AS bytes
             FROM pg_database WHERE NOT datistemplate ORDER BY 1"
                .into(),
            None,
        ),
        "replication" => (
            "SELECT application_name AS application, host(client_addr) AS client, state, sync_state, pg_wal_lsn_diff(sent_lsn, replay_lsn)::text AS lag_bytes,
                    round(extract(epoch FROM replay_lag)::numeric, 3)::text AS replay_lag_seconds FROM pg_stat_replication"
                .into(),
            Some("Empty if there is no replica, or if your role may not see it."),
        ),
        "slowQueries" => {
            let r = s.fetch("SELECT quote_ident(n.nspname) || '.pg_stat_statements' FROM pg_extension e JOIN pg_namespace n ON n.oid = e.extnamespace WHERE extname = 'pg_stat_statements'", &[]).await?;
            let Some(view) = r.first().and_then(|r| opt(r, 0)) else {
                return Err(Error::unsupported("The extension pg_stat_statements is not installed in this database.")
                    .hint("An administrator can enable it. The server must also load it through shared_preload_libraries."));
            };
            let sql = format!(
                "SELECT calls::text AS calls, round(total_exec_time::numeric, 1)::text AS total_ms, round(mean_exec_time::numeric, 2)::text AS mean_ms,
                        round(max_exec_time::numeric, 1)::text AS max_ms, rows::text AS rows, shared_blks_hit::text AS blocks_hit,
                        shared_blks_read::text AS blocks_read, left(query, 4000) AS query
                 FROM {view} WHERE dbid = (SELECT oid FROM pg_database WHERE datname = current_database()) ORDER BY total_exec_time DESC LIMIT 100"
            );
            (sql, Some("Measured by pg_stat_statements since its last reset, ordered by total time."))
        }
        other => return Err(Error::new(Kind::Unsupported, format!("PostgreSQL has no “{other}” view."))),
    };
    let out = s.run(&sql, 1000).await?;
    let columns = out.columns.into_iter().map(|c| {
        let number = ["bytes", "seconds", "_ms", "rows", "scans", "calls", "blocks", "pid"].iter().any(|n| c.name.contains(n))
            && c.name != "blocked_by";
        Column { category: if number { Category::Number } else { c.category }, ..c }
    });
    Ok(Grid { columns: columns.collect(), rows: out.rows, note: note.map(Into::into) })
}

/// Stops one statement, or ends the whole session.
pub async fn stop_session(s: &mut dyn Session, pid: &str, terminate: bool) -> Result<()> {
    pid.parse::<i32>().map_err(|_| Error::invalid("Not a process number."))?;
    let f = if terminate { "pg_terminate_backend" } else { "pg_cancel_backend" };
    let r = s.fetch(&format!("SELECT {f}($1::int)::text"), &[pid.into()]).await?;
    if r.first().map(|r| text(r, 0)).as_deref() == Some("true") {
        Ok(())
    } else {
        Err(Error::new(Kind::NotFound, "This session has already ended."))
    }
}
