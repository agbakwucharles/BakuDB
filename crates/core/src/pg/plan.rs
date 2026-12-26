use crate::{
    adapter::Session,
    error::{Error, Result},
    model::*,
    sql,
};
use serde_json::Value;

/// `analyze` runs the statement inside a transaction that is always rolled back.
pub async fn explain(s: &mut dyn Session, text: &str, analyze: bool) -> Result<Plan> {
    let list = sql::split(Engine::Postgres, text);
    let [st] = list.as_slice() else { return Err(Error::invalid("Select exactly one statement to explain.")) };
    let mut plan = Plan { measured: analyze, ..Default::default() };
    let options = if analyze { "ANALYZE, BUFFERS, VERBOSE, FORMAT JSON" } else { "VERBOSE, FORMAT JSON" };
    let sql = format!("EXPLAIN ({options}) {}", st.text);
    let out = if analyze {
        if s.tx_state().await? == TxState::None {
            s.exec("BEGIN", &[]).await?;
            let out = s.run(&sql, 100).await;
            s.exec("ROLLBACK", &[]).await?;
            plan.notes.push("The statement ran inside a transaction that was rolled back. Sequences, and work done outside the database, are not undone.".into());
            out
        } else {
            s.exec("SAVEPOINT bakudb_explain", &[]).await?;
            let out = s.run(&sql, 100).await;
            s.exec("ROLLBACK TO SAVEPOINT bakudb_explain", &[]).await?;
            s.exec("RELEASE SAVEPOINT bakudb_explain", &[]).await?;
            plan.notes.push("The statement ran inside your open transaction and was rolled back to a savepoint.".into());
            out
        }
    } else {
        plan.notes.push("Estimates of the query planner. The statement was not run.".into());
        s.run(&sql, 100).await
    };
    let prefix = sql.len() - st.text.len();
    let out = out.map_err(|mut e| {
        e.position = e.position.and_then(|p| p.checked_sub(prefix));
        e
    })?;
    plan.raw = out.rows.iter().filter_map(|r| r.first()?.text()).collect::<Vec<_>>().join("\n");
    let json: Value = serde_json::from_str(&plan.raw)?;
    let top = &json[0];
    plan.planning_ms = top["Planning Time"].as_f64();
    plan.execution_ms = top["Execution Time"].as_f64();
    plan.root = Some(node(&top["Plan"]));
    Ok(plan)
}

fn node(v: &Value) -> PlanNode {
    let text = |k: &str| v[k].as_str().map(String::from);
    let n = |k: &str| v[k].as_f64();
    let target = match (text("Relation Name"), text("Index Name")) {
        (Some(r), Some(i)) => Some(format!("{r} using {i}")),
        (r, i) => r.or(i).or_else(|| text("CTE Name")).or_else(|| text("Function Name")),
    };
    const SHOWN: &[&str] = &[
        "Node Type",
        "Relation Name",
        "Index Name",
        "Join Type",
        "Startup Cost",
        "Total Cost",
        "Plan Rows",
        "Actual Rows",
        "Actual Loops",
        "Actual Total Time",
        "Actual Startup Time",
        "Shared Hit Blocks",
        "Shared Read Blocks",
        "Plans",
        "Parallel Aware",
        "Async Capable",
        "Parent Relationship",
        "Disabled",
    ];
    let details = v
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, v)| !SHOWN.contains(&k.as_str()) && !(k.ends_with("Blocks") && v.as_f64() == Some(0.0)) && !v.is_object())
        .map(|(k, v)| {
            let shown = match v {
                Value::String(s) => s.clone(),
                Value::Array(a) => a.iter().map(|x| x.as_str().map_or(x.to_string(), Into::into)).collect::<Vec<_>>().join(", "),
                other => other.to_string(),
            };
            (k.clone(), shown)
        })
        .collect();
    PlanNode {
        title: text("Node Type").unwrap_or_else(|| "Step".into()),
        target,
        join_type: text("Join Type"),
        details,
        startup_cost: n("Startup Cost"),
        total_cost: n("Total Cost"),
        estimated_rows: n("Plan Rows"),
        actual_rows: n("Actual Rows"),
        loops: n("Actual Loops"),
        actual_ms: n("Actual Total Time"),
        shared_hit: n("Shared Hit Blocks"),
        shared_read: n("Shared Read Blocks"),
        children: v["Plans"].as_array().into_iter().flatten().map(node).collect(),
    }
}
