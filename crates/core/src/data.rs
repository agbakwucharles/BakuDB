//! Browsing and editing the rows of a table.

use crate::{
    adapter::*,
    error::{Error, Kind, Result},
    model::*,
    sql::{
        dialect::{cell_literal, literal},
        ident, qualified,
        split::check_expression,
    },
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filter {
    pub column: String,
    /// `=`, `<>`, `<`, `<=`, `>`, `>=`, `contains`, `startsWith`, `endsWith`, `in`, `isNull`, `notNull`
    pub op: String,
    #[serde(default)]
    pub value: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sort {
    pub column: String,
    pub desc: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Browse {
    pub schema: String,
    pub table: String,
    /// Empty means all.
    pub columns: Vec<String>,
    pub filters: Vec<Filter>,
    /// Filters are joined with OR instead of AND.
    pub any: bool,
    /// A condition written by the user
    pub condition: String,
    pub sort: Vec<Sort>,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    /// Values of the row key, in the order of its columns
    pub keys: Vec<Row>,
    pub has_more: bool,
    /// The statement that was sent, without its bound values
    pub sql: String,
}

/// Placeholders count in PostgreSQL and SQLite, and are all alike in MySQL.
struct Binder {
    engine: Engine,
    params: Vec<Param>,
}
impl Binder {
    fn new(engine: Engine) -> Self {
        Self { engine, params: vec![] }
    }
    fn add(&mut self, p: Param) -> String {
        self.params.push(p);
        match self.engine {
            Engine::Postgres => format!("${}", self.params.len()),
            Engine::Sqlite => format!("?{}", self.params.len()),
            _ => "?".into(),
        }
    }
}

/// The value as text, exactly as the server writes it.
fn select_expr(e: Engine, c: &ColumnDef) -> String {
    let name = ident(e, &c.name);
    match (e, c.category) {
        (Engine::Postgres, Some(Category::Binary)) => name,
        (Engine::Postgres, _) => format!("{name}::text"),
        _ => name,
    }
}

fn find<'a>(t: &'a TableDetail, name: &str) -> Result<&'a ColumnDef> {
    t.columns.iter().find(|c| c.name == name).ok_or_else(|| Error::new(Kind::NotFound, format!("{} has no column “{name}”.", t.name)))
}

fn like_pattern(op: &str, v: &str) -> String {
    let v = v.replace('!', "!!").replace('%', "!%").replace('_', "!_");
    match op {
        "startsWith" => format!("{v}%"),
        "endsWith" => format!("%{v}"),
        _ => format!("%{v}%"),
    }
}

fn where_clause(e: Engine, t: &TableDetail, b: &Browse, bind: &mut Binder) -> Result<String> {
    let mut parts = Vec::new();
    for f in &b.filters {
        let c = find(t, &f.column)?;
        let name = ident(e, &c.name);
        let as_text = match e {
            Engine::Postgres => format!("{name}::text"),
            Engine::Sqlite => format!("CAST({name} AS TEXT)"),
            _ => format!("CAST({name} AS CHAR)"),
        };
        parts.push(match f.op.as_str() {
            "isNull" => format!("{name} IS NULL"),
            "notNull" => format!("{name} IS NOT NULL"),
            op @ ("=" | "<>" | "<" | "<=" | ">" | ">=") => {
                let p = bind.add(Param::Text(f.value.clone()));
                // These types have no comparison operators of their own.
                let name = if matches!(c.type_name.as_str(), "json" | "xml" | "point") { &as_text } else { &name };
                format!("{name} {op} {p}")
            }
            op @ ("contains" | "startsWith" | "endsWith") => {
                let p = bind.add(Param::Text(like_pattern(op, &f.value)));
                let like = if e == Engine::Postgres { "ILIKE" } else { "LIKE" };
                format!("{as_text} {like} {p} ESCAPE '!'")
            }
            "in" => {
                let list: Vec<String> = f.value.split(',').map(|v| bind.add(Param::Text(v.trim().into()))).collect();
                format!("{name} IN ({})", list.join(", "))
            }
            op => return Err(Error::invalid(format!("“{op}” is not a filter."))),
        });
    }
    let mut out = parts.join(if b.any { " OR " } else { " AND " });
    if !b.condition.trim().is_empty() {
        check_expression(e, &b.condition)?;
        // The line breaks keep a trailing comment from hiding the parenthesis.
        let own = format!("(\n{}\n)", b.condition.trim());
        out = if out.is_empty() { own } else { format!("({out}) AND {own}") };
    }
    Ok(if out.is_empty() { out } else { format!(" WHERE {out}") })
}

fn order_clause(e: Engine, t: &TableDetail, b: &Browse) -> Result<String> {
    let mut parts = Vec::new();
    // With the table in front. PostgreSQL would otherwise sort by the selected text, where 10 comes before 9.
    let of = |c: &str| format!("{}.{}", ident(e, &t.name), ident(e, c));
    for s in &b.sort {
        let c = find(t, &s.column)?;
        // These types have no order of their own in PostgreSQL.
        let cast = if e == Engine::Postgres && matches!(c.type_name.as_str(), "json" | "xml") { "::text" } else { "" };
        let name = format!("{}{cast}", of(&c.name));
        // Missing values come last in both directions.
        let nulls = if e == Engine::Postgres && s.desc { " NULLS LAST" } else { "" };
        parts.push(format!("{name}{}{nulls}", if s.desc { " DESC" } else { "" }));
    }
    // The row key makes pages stable when sorted values repeat.
    for k in &t.row_key.columns {
        if !b.sort.iter().any(|s| &s.column == k) {
            parts.push(of(k));
        }
    }
    Ok(if parts.is_empty() { String::new() } else { format!(" ORDER BY {}", parts.join(", ")) })
}

fn wanted<'a>(t: &'a TableDetail, b: &Browse) -> Result<Vec<&'a ColumnDef>> {
    if b.columns.is_empty() { Ok(t.columns.iter().collect()) } else { b.columns.iter().map(|c| find(t, c)).collect() }
}

/// The query for a whole filtered table, for exports
pub fn select_all(e: Engine, t: &TableDetail, b: &Browse) -> Result<(String, Vec<Param>, Vec<Column>)> {
    let mut bind = Binder::new(e);
    let cols = wanted(t, b)?;
    let list = cols.iter().map(|c| format!("{} AS {}", select_expr(e, c), ident(e, &c.name))).collect::<Vec<_>>().join(", ");
    let sql =
        format!("SELECT {list} FROM {}{}{}", qualified(e, &t.schema, &t.name), where_clause(e, t, b, &mut bind)?, order_clause(e, t, b)?);
    Ok((sql, bind.params, cols.into_iter().map(as_column).collect()))
}

fn as_column(c: &ColumnDef) -> Column {
    Column { name: c.name.clone(), type_name: c.type_name.clone(), category: c.category.unwrap_or(Category::Other) }
}

pub async fn browse(e: Engine, s: &mut dyn Session, t: &TableDetail, b: &Browse) -> Result<Page> {
    let mut bind = Binder::new(e);
    let cols = wanted(t, b)?;
    let limit = b.limit.clamp(1, 10_000);
    let key_expr = |k: &String| t.columns.iter().find(|c| &c.name == k).map_or_else(|| ident(e, k), |c| select_expr(e, c));
    let list: Vec<String> = cols.iter().map(|c| select_expr(e, c)).chain(t.row_key.columns.iter().map(key_expr)).collect();
    let sql = format!(
        "SELECT {} FROM {}{}{} LIMIT {} OFFSET {}",
        if list.is_empty() { "NULL".into() } else { list.join(", ") },
        qualified(e, &t.schema, &t.name),
        where_clause(e, t, b, &mut bind)?,
        order_clause(e, t, b)?,
        limit + 1,
        b.offset
    );
    let mut rows = s.fetch(&sql, &bind.params).await?;
    let has_more = rows.len() > limit;
    rows.truncate(limit);
    let keys = rows.iter_mut().map(|r| r.split_off(cols.len())).collect();
    Ok(Page { columns: cols.into_iter().map(as_column).collect(), rows, keys, has_more, sql })
}

/// Counts every matching row. Only run when the user asks for it.
pub async fn count(e: Engine, s: &mut dyn Session, t: &TableDetail, b: &Browse) -> Result<i64> {
    let mut bind = Binder::new(e);
    let sql = format!("SELECT count(*) FROM {}{}", qualified(e, &t.schema, &t.name), where_clause(e, t, b, &mut bind)?);
    let r = s.fetch(&sql, &bind.params).await?;
    r.first().and_then(|r| r.first()?.text()?.parse().ok()).ok_or_else(|| Error::internal("The server did not return a count."))
}

/// One complete value, for cells that were shortened in the grid
pub async fn value(e: Engine, s: &mut dyn Session, t: &TableDetail, key: &BTreeMap<String, Edit>, column: &str) -> Result<Cell> {
    let mut bind = Binder::new(e);
    let cond = key_condition(e, t, key, &mut bind)?;
    let sql = format!("SELECT {} FROM {} WHERE {cond}", select_expr(e, find(t, column)?), qualified(e, &t.schema, &t.name));
    let mut r = s.fetch(&sql, &bind.params).await?;
    match r.len() {
        1 => Ok(r.remove(0).remove(0)),
        _ => Err(Error::new(Kind::Conflict, "This row was changed or deleted in the meantime.")),
    }
}

/// A new value for a cell
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", tag = "t", content = "v")]
pub enum Edit {
    Null,
    Default,
    Text(String),
    Hex(String),
}

impl Edit {
    fn param(&self) -> Result<Param> {
        Ok(match self {
            Self::Null => Param::Null,
            Self::Text(s) => Param::Text(s.clone()),
            Self::Hex(h) => Param::Bytes(unhex(h).ok_or_else(|| Error::invalid("Binary values need pairs of hexadecimal digits."))?),
            Self::Default => return Err(Error::internal("DEFAULT is not a value")),
        })
    }
    fn sql(&self, e: Engine) -> Result<String> {
        Ok(match self {
            Self::Default => "DEFAULT".into(),
            Self::Null => "NULL".into(),
            Self::Text(s) => literal(e, s),
            Self::Hex(h) => {
                cell_literal(e, &Cell::Bytes(unhex(h).ok_or_else(|| Error::invalid("Binary values need pairs of hexadecimal digits."))?))
            }
        })
    }
}

type Values = BTreeMap<String, Edit>;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum RowChange {
    Insert {
        values: Values,
    },
    /// `original` holds the values that were on screen, to notice changes by others.
    Update {
        key: Values,
        values: Values,
        #[serde(default)]
        original: Values,
    },
    Delete {
        key: Values,
        #[serde(default)]
        original: Values,
    },
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Applied {
    pub inserted: usize,
    pub updated: usize,
    pub deleted: usize,
}

fn key_condition(e: Engine, t: &TableDetail, key: &Values, bind: &mut Binder) -> Result<String> {
    if let Some(why) = t.not_editable.as_ref().filter(|_| t.row_key.kind.is_none()) {
        return Err(Error::unsupported(why.clone()));
    }
    // The key comes from this table's metadata, never from what the interface claims.
    if key.len() != t.row_key.columns.len() || t.row_key.columns.is_empty() {
        return Err(Error::invalid("The row key is incomplete."));
    }
    let mut parts = Vec::new();
    for k in &t.row_key.columns {
        let v = key.get(k).ok_or_else(|| Error::invalid(format!("The row key needs a value for “{k}”.")))?;
        if matches!(v, Edit::Null | Edit::Default) {
            return Err(Error::invalid(format!("The row key “{k}” is empty.")));
        }
        parts.push(format!("{} = {}", ident(e, k), bind.add(v.param()?)));
    }
    Ok(parts.join(" AND "))
}

/// Compares the values that were on screen. Types without a reliable comparison are left out.
fn unchanged(e: Engine, t: &TableDetail, original: &Values, bind: &mut Binder) -> Result<String> {
    let mut out = String::new();
    for (name, v) in original {
        let c = find(t, name)?;
        let lower = c.type_name.to_lowercase();
        if lower.starts_with("float") || lower.starts_with("real") || lower.starts_with("double") {
            continue;
        }
        let q = ident(e, name);
        let p = bind.add(v.param()?);
        out.push_str(&match (e, c.category) {
            (Engine::Postgres, Some(Category::Binary)) => format!(" AND {q} IS NOT DISTINCT FROM {p}::bytea"),
            (Engine::Postgres, _) => format!(" AND {q}::text IS NOT DISTINCT FROM {p}::text"),
            // Without a declared type SQLite would compare a number with a text.
            (Engine::Sqlite, _) if matches!(v, Edit::Text(_)) => format!(" AND CAST({q} AS TEXT) IS {p}"),
            (Engine::Sqlite, _) => format!(" AND {q} IS {p}"),
            (_, Some(Category::Json)) => format!(" AND CAST({q} AS CHAR) <=> {p}"),
            _ => format!(" AND {q} <=> {p}"),
        });
    }
    Ok(out)
}

/// `shown` writes values into the text for the preview. The real statement binds them.
fn statement(e: Engine, t: &TableDetail, c: &RowChange, shown: bool) -> Result<(String, Vec<Param>)> {
    if let Some(why) = &t.not_editable {
        return Err(Error::unsupported(why.clone()));
    }
    let table = qualified(e, &t.schema, &t.name);
    let mut bind = Binder::new(e);
    let writable = |name: &str| -> Result<()> {
        if find(t, name)?.generated.is_some() {
            Err(Error::invalid(format!("“{name}” is calculated by the database.")))
        } else {
            Ok(())
        }
    };
    let put = |v: &Edit, bind: &mut Binder| -> Result<String> {
        if *v == Edit::Default && e == Engine::Sqlite {
            return Err(Error::unsupported("SQLite can use a default only when a row is inserted without that column."));
        }
        if shown || *v == Edit::Default { v.sql(e) } else { Ok(bind.add(v.param()?)) }
    };
    let preview_key = |key: &Values| -> Result<String> {
        key_condition(e, t, key, &mut Binder::new(e))?;
        Ok(t.row_key
            .columns
            .iter()
            .filter_map(|k| key.get(k).map(|v| v.sql(e).map(|v| format!("{} = {v}", ident(e, k)))))
            .collect::<Result<Vec<_>>>()?
            .join(" AND "))
    };
    let sql = match c {
        RowChange::Insert { values } => {
            let given: Vec<_> = values.iter().filter(|(_, v)| !(e == Engine::Sqlite && **v == Edit::Default)).collect();
            let mut names = Vec::new();
            let mut list = Vec::new();
            for (n, v) in given {
                writable(n)?;
                names.push(ident(e, n));
                list.push(put(v, &mut bind)?);
            }
            match (names.is_empty(), e.is_mysql()) {
                (true, true) => format!("INSERT INTO {table} () VALUES ()"),
                (true, false) => format!("INSERT INTO {table} DEFAULT VALUES"),
                _ => format!("INSERT INTO {table} ({}) VALUES ({})", names.join(", "), list.join(", ")),
            }
        }
        RowChange::Update { key, values, original } => {
            if values.is_empty() {
                return Err(Error::invalid("The row has no changes."));
            }
            let mut set = Vec::new();
            for (n, v) in values {
                writable(n)?;
                set.push(format!("{} = {}", ident(e, n), put(v, &mut bind)?));
            }
            let cond = if shown {
                preview_key(key)?
            } else {
                format!("{}{}", key_condition(e, t, key, &mut bind)?, unchanged(e, t, original, &mut bind)?)
            };
            format!("UPDATE {table} SET {} WHERE {cond}", set.join(", "))
        }
        RowChange::Delete { key, original } => {
            let cond = if shown {
                preview_key(key)?
            } else {
                format!("{}{}", key_condition(e, t, key, &mut bind)?, unchanged(e, t, original, &mut bind)?)
            };
            format!("DELETE FROM {table} WHERE {cond}")
        }
    };
    Ok((sql, bind.params))
}

pub fn preview(e: Engine, t: &TableDetail, changes: &[RowChange]) -> Result<String> {
    changes.iter().map(|c| Ok(format!("{};\n", statement(e, t, c, true)?.0))).collect()
}

/// Applies all changes, or none of them.
pub async fn apply(e: Engine, s: &mut dyn Session, t: &TableDetail, changes: &[RowChange]) -> Result<Applied> {
    let list = changes.iter().map(|c| statement(e, t, c, false)).collect::<Result<Vec<_>>>()?;
    s.exec(if e == Engine::Sqlite { "BEGIN IMMEDIATE" } else { "BEGIN" }, &[]).await?;
    let result = async {
        let mut done = Applied::default();
        for (n, (c, (sql, params))) in changes.iter().zip(&list).enumerate() {
            let rows = s.exec(sql, params).await.map_err(|x| x.data(serde_json::json!({ "change": n })))?;
            let counter = match c {
                RowChange::Insert { .. } => &mut done.inserted,
                RowChange::Update { .. } => &mut done.updated,
                RowChange::Delete { .. } => &mut done.deleted,
            };
            *counter += 1;
            if rows != 1 {
                let m = if rows == 0 {
                    "This row was changed or deleted by someone else since it was loaded.".into()
                } else {
                    format!("This change would affect {rows} rows instead of one.")
                };
                return Err(Error::new(Kind::Conflict, format!("{m} Nothing was saved.")).data(serde_json::json!({ "change": n })));
            }
        }
        Ok(done)
    }
    .await;
    match result {
        Ok(done) => {
            s.exec("COMMIT", &[]).await.map_err(|x| {
                if x.kind == Kind::ConnectionLost {
                    Error::new(
                        Kind::ConnectionLost,
                        "The connection was lost while saving. It is not known whether the changes were saved. Reload the table to check.",
                    )
                } else {
                    x
                }
            })?;
            Ok(done)
        }
        Err(x) => {
            let _ = s.exec("ROLLBACK", &[]).await;
            Err(x)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> TableDetail {
        let col = |n: &str, t: &str, c| ColumnDef { name: n.into(), type_name: t.into(), category: Some(c), ..Default::default() };
        let mut t = TableDetail {
            schema: "s".into(),
            name: "t".into(),
            kind: "table".into(),
            columns: vec![col("id", "integer", Category::Number), col("a\"b", "text", Category::Text), col("j", "json", Category::Json)],
            primary_key: Some(KeyDef { name: None, columns: vec!["id".into()] }),
            ..Default::default()
        };
        t.pick_row_key();
        t
    }
    fn vals(v: &[(&str, &str)]) -> Values {
        v.iter().map(|(k, v)| (k.to_string(), Edit::Text(v.to_string()))).collect()
    }

    #[test]
    fn values_are_bound_and_names_quoted() {
        let c = RowChange::Update {
            key: vals(&[("id", "1")]),
            values: vals(&[("a\"b", "x'; drop table t; --")]),
            original: vals(&[("j", "{}")]),
        };
        let (sql, params) = statement(Engine::Postgres, &table(), &c, false).unwrap();
        assert_eq!(sql, "UPDATE \"s\".\"t\" SET \"a\"\"b\" = $1 WHERE \"id\" = $2 AND \"j\"::text IS NOT DISTINCT FROM $3::text");
        assert_eq!(params.len(), 3);
        assert_eq!(
            preview(Engine::Postgres, &table(), &[c]).unwrap(),
            "UPDATE \"s\".\"t\" SET \"a\"\"b\" = 'x''; drop table t; --' WHERE \"id\" = '1';\n"
        );
    }

    #[test]
    fn refuses_rows_that_cannot_be_identified() {
        let mut t = table();
        (t.primary_key, t.row_key, t.not_editable) = (None, RowKey::default(), None);
        t.pick_row_key();
        assert!(statement(Engine::Postgres, &t, &RowChange::Delete { key: vals(&[("id", "1")]), original: Values::new() }, false).is_err());
        let wrong_key = RowChange::Delete { key: vals(&[("a\"b", "1")]), original: Values::new() };
        assert!(statement(Engine::Postgres, &table(), &wrong_key, false).is_err());
    }

    #[test]
    fn filters_escape_wildcards_and_reject_unknown_columns() {
        let f = |c: &str, op: &str, v: &str| Browse {
            filters: vec![Filter { column: c.into(), op: op.into(), value: v.into() }],
            ..Default::default()
        };
        let (sql, p, _) = select_all(Engine::Postgres, &table(), &f("a\"b", "contains", "50%_!")).unwrap();
        assert!(sql.contains("\"a\"\"b\"::text ILIKE $1 ESCAPE '!'"), "{sql}");
        assert_eq!(p, [Param::Text("%50!%!_!!%".into())]);
        assert!(select_all(Engine::Postgres, &table(), &f("nope", "=", "1")).is_err());
        assert!(select_all(Engine::Postgres, &table(), &f("id", "= 1 or", "1")).is_err());
        let own = Browse { condition: "id > 1 -- all".into(), ..Default::default() };
        assert!(select_all(Engine::Mysql, &table(), &own).unwrap().0.contains("(\nid > 1 -- all\n)"));
    }
}
