//! Source code for developers, made from the structure of tables.

use crate::{
    config::Profile,
    ddl,
    model::*,
    sql::{dialect::list, ident, qualified},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Target {
    Prisma,
    Typescript,
    /// Pydantic
    Python,
    Sqlalchemy,
    Sql,
    Queries,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Code {
    pub text: String,
    /// `prisma`, `typescript`, `python` or `sql`
    pub language: &'static str,
    pub extension: &'static str,
    /// What could not be expressed
    pub notes: Vec<String>,
}

struct Notes(Vec<String>);
impl Notes {
    fn add(&mut self, n: String) {
        if !self.0.contains(&n) {
            self.0.push(n);
        }
    }
}

fn words(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut lower = false;
    for c in s.chars() {
        if !c.is_alphanumeric() {
            lower = false;
            out.push(String::new());
            continue;
        }
        if out.is_empty() || (c.is_uppercase() && lower) {
            out.push(String::new());
        }
        lower = c.is_lowercase() || c.is_ascii_digit();
        out.last_mut().expect("just pushed").push(c);
    }
    out.retain(|w| !w.is_empty());
    out
}
fn safe(s: String) -> String {
    if s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit()) { format!("_{s}") } else { s }
}
pub fn pascal(s: &str) -> String {
    let f = |w: &String| {
        let mut c = w.chars();
        c.next().map(|x| x.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
    };
    safe(words(s).iter().map(f).collect())
}
fn snake(s: &str) -> String {
    safe(words(s).join("_").to_lowercase())
}
fn plain(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The type without length and array, how it is measured, and whether it is a list
fn parse(t: &str) -> (String, Option<String>, bool) {
    let lower = t.to_lowercase();
    let array = lower.ends_with("[]");
    let base = lower.trim_end_matches("[]");
    let (name, size) = match (base.find('('), base.find(')')) {
        (Some(a), Some(b)) if a < b => (format!("{}{}", &base[..a], &base[b + 1..]), Some(base[a + 1..b].to_string())),
        _ => (base.to_string(), None),
    };
    (name.trim().replace("  ", " "), size, array)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Int,
    BigInt,
    Float,
    Decimal,
    Bool,
    Text,
    Uuid,
    Json,
    Bytes,
    Date,
    Time,
    DateTime,
    Enum,
    Unknown,
}

fn kind(e: Engine, c: &ColumnDef) -> (Kind, bool) {
    if c.enum_values.is_some() {
        return (Kind::Enum, parse(&c.type_name).2);
    }
    let (name, size, array) = parse(&c.type_name);
    let k = match name.trim_end_matches(" unsigned") {
        "tinyint" if size.as_deref() == Some("1") => Kind::Bool,
        "bigint" | "int8" | "bigserial" => Kind::BigInt,
        // SQLite integers have 64 bits.
        "integer" | "int" if e == Engine::Sqlite => Kind::Int,
        "integer" | "int" | "int4" | "int2" | "smallint" | "mediumint" | "tinyint" | "year" | "serial" => Kind::Int,
        "real" | "double precision" | "double" | "float" | "float4" | "float8" => Kind::Float,
        "numeric" | "decimal" | "money" => Kind::Decimal,
        "boolean" | "bool" => Kind::Bool,
        "uuid" => Kind::Uuid,
        "json" | "jsonb" => Kind::Json,
        "date" => Kind::Date,
        n if n.starts_with("timestamp") || n == "datetime" => Kind::DateTime,
        n if n.starts_with("time") => Kind::Time,
        n if n.ends_with("blob") || n.ends_with("binary") || n == "bytea" || n == "bit" => Kind::Bytes,
        n if n.contains("char")
            || n.ends_with("text")
            || matches!(n, "citext" | "name" | "inet" | "cidr" | "macaddr" | "xml" | "set" | "clob") =>
        {
            Kind::Text
        }
        _ => Kind::Unknown,
    };
    (k, array)
}

pub fn generate(e: Engine, target: Target, tables: &[TableDetail]) -> Code {
    let mut n = Notes(vec![]);
    let real: Vec<&TableDetail> = tables.iter().filter(|t| target == Target::Sql || t.is_table()).collect();
    let views: Vec<&str> = tables.iter().filter(|t| !t.is_table() && target != Target::Sql).map(|t| t.name.as_str()).collect();
    if !views.is_empty() {
        n.add(format!("Views were left out: {}.", views.join(", ")));
    }
    let (text, language, extension) = match target {
        Target::Prisma => (prisma(e, &real, &mut n), "prisma", "prisma"),
        Target::Typescript => (typescript(e, &real, &mut n), "typescript", "ts"),
        Target::Python => (pydantic(e, &real, &mut n), "python", "py"),
        Target::Sqlalchemy => (sqlalchemy(e, &real, &mut n), "python", "py"),
        Target::Sql => (real.iter().map(|t| ddl::create_script(e, t)).collect::<Vec<_>>().join("\n\n") + "\n", "sql", "sql"),
        Target::Queries => (queries(e, &real), "sql", "sql"),
    };
    Code { text, language, extension, notes: n.0 }
}

fn unknown(n: &mut Notes, t: &TableDetail, c: &ColumnDef, used: &str) {
    n.add(format!("{}.{} has the type “{}”, which has no equivalent here. {used}", t.name, c.name, c.type_name));
}

fn enum_name(e: Engine, t: &TableDetail, c: &ColumnDef) -> String {
    // MySQL enums belong to their column and have no name.
    if e == Engine::Postgres { pascal(parse_name(&c.type_name)) } else { pascal(&format!("{} {}", t.name, c.name)) }
}
fn parse_name(t: &str) -> &str {
    let t = t.trim_end_matches("[]");
    t.rsplit_once('.').map_or(t, |x| x.1).trim_matches('"')
}

// ---- Prisma ----

fn prisma(e: Engine, tables: &[&TableDetail], n: &mut Notes) -> String {
    let provider = match e {
        Engine::Postgres => "postgresql",
        Engine::Sqlite => "sqlite",
        _ => "mysql",
    };
    let mut out = format!(
        "datasource db {{\n  provider = \"{provider}\"\n  url      = env(\"DATABASE_URL\")\n}}\n\ngenerator client {{\n  provider = \"prisma-client-js\"\n}}\n"
    );
    let model = |t: &TableDetail| pascal(&t.name);
    let mut enums = BTreeSet::new();
    let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let field = |s: &str| if plain(s) { s.to_string() } else { snake(s).trim_start_matches('_').to_string() };
    for t in tables {
        let single = t.primary_key.as_ref().filter(|k| k.columns.len() == 1).map(|k| k.columns[0].as_str());
        let mut lines: Vec<(String, String, String)> = Vec::new();
        let mut taken: BTreeSet<String> = t.columns.iter().map(|c| field(&c.name)).collect();
        for c in &t.columns {
            let (k, array) = kind(e, c);
            let mut attrs = Vec::new();
            let (name, size, _) = parse(&c.type_name);
            let ty = match k {
                Kind::Int => "Int".into(),
                Kind::BigInt => "BigInt".into(),
                Kind::Float => "Float".into(),
                Kind::Decimal => "Decimal".into(),
                Kind::Bool => "Boolean".into(),
                Kind::Text | Kind::Uuid => "String".into(),
                Kind::Json => "Json".into(),
                Kind::Bytes => "Bytes".into(),
                Kind::Date | Kind::Time | Kind::DateTime => "DateTime".into(),
                Kind::Enum => {
                    let id = enum_name(e, t, c);
                    let mut body = String::new();
                    for v in c.enum_values.iter().flatten() {
                        body.push_str(&if plain(v) {
                            format!("  {v}\n")
                        } else {
                            format!(
                                "  {} @map(\"{}\")\n",
                                safe(snake(v)).replacen('_', "v_", usize::from(!v.starts_with(char::is_alphabetic))),
                                quote(v)
                            )
                        });
                    }
                    let map = if e == Engine::Postgres && parse_name(&c.type_name) != id {
                        format!("\n  @@map(\"{}\")\n", quote(parse_name(&c.type_name)))
                    } else {
                        String::new()
                    };
                    enums.insert(format!("enum {id} {{\n{body}{map}}}\n"));
                    id
                }
                Kind::Unknown => {
                    unknown(n, t, c, "Prisma marks it as Unsupported, so its client cannot read it.");
                    format!("Unsupported(\"{}\")", quote(&c.type_name))
                }
            };
            let native = match (e, k, name.as_str()) {
                (_, Kind::Text, "varchar" | "character varying") => size.map(|s| format!("@db.VarChar({s})")),
                (_, Kind::Text, "char" | "character") => size.map(|s| format!("@db.Char({s})")),
                (Engine::Postgres, Kind::Uuid, _) => Some("@db.Uuid".into()),
                (Engine::Postgres, Kind::Json, "json") => Some("@db.Json".into()),
                (Engine::Postgres, Kind::Int, "smallint") => Some("@db.SmallInt".into()),
                (Engine::Postgres, Kind::Float, "real") => Some("@db.Real".into()),
                (Engine::Postgres, Kind::DateTime, x) if x.contains("with time zone") && !x.contains("without") => {
                    Some("@db.Timestamptz".into())
                }
                (Engine::Postgres, Kind::DateTime, _) => Some("@db.Timestamp".into()),
                (Engine::Postgres | Engine::Mysql | Engine::Mariadb, Kind::Date, _) => Some("@db.Date".into()),
                (Engine::Postgres | Engine::Mysql | Engine::Mariadb, Kind::Time, _) => Some("@db.Time".into()),
                (Engine::Postgres | Engine::Mysql | Engine::Mariadb, Kind::Decimal, _) => {
                    size.map(|s| format!("@db.Decimal({})", s.replace(',', ", ")))
                }
                (Engine::Mysql | Engine::Mariadb, Kind::Text, x) if x.ends_with("text") => {
                    Some(format!("@db.{}", pascal(&x.replace("text", " text"))))
                }
                _ => None,
            }
            .filter(|_| e != Engine::Sqlite);
            if single == Some(c.name.as_str()) {
                attrs.push("@id".into());
            }
            if t.uniques.iter().any(|u| u.columns == [c.name.clone()]) {
                attrs.push("@unique".into());
            }
            // An INTEGER PRIMARY KEY numbers itself in SQLite.
            let serial = c.identity.is_some()
                || c.default.as_deref().is_some_and(|d| d.starts_with("nextval("))
                || (e == Engine::Sqlite && single == Some(c.name.as_str()) && k == Kind::Int);
            if serial {
                attrs.push("@default(autoincrement())".into());
            } else if let Some(d) = &c.default {
                let bare = d.split("::").next().unwrap_or(d).trim();
                let up = bare.to_uppercase();
                attrs.push(match () {
                    () if up.starts_with("NOW(") || up.starts_with("CURRENT_TIMESTAMP") => "@default(now())".into(),
                    () if matches!(k, Kind::Int | Kind::Float | Kind::Decimal | Kind::BigInt) && bare.parse::<f64>().is_ok() => {
                        format!("@default({bare})")
                    }
                    () if k == Kind::Bool && matches!(up.as_str(), "TRUE" | "FALSE" | "1" | "0") => {
                        format!("@default({})", matches!(up.as_str(), "TRUE" | "1"))
                    }
                    () if k == Kind::Text && bare.starts_with('\'') && bare.ends_with('\'') && bare.len() > 1 => {
                        format!("@default(\"{}\")", quote(&bare[1..bare.len() - 1].replace("''", "'")))
                    }
                    () => format!("@default(dbgenerated(\"{}\"))", quote(d)),
                });
            }
            if c.generated.is_some() {
                n.add(format!("{}.{} is calculated by the database. Prisma cannot express that.", t.name, c.name));
            }
            let f = field(&c.name);
            if f != c.name {
                attrs.push(format!("@map(\"{}\")", quote(&c.name)));
            }
            attrs.extend(native);
            let mark = if array {
                "[]"
            } else if c.nullable {
                "?"
            } else {
                ""
            };
            lines.push((f, format!("{ty}{mark}"), attrs.join(" ")));
        }
        // Relations of this table, and the other side of those that point to it
        let many = |a: &TableDetail, b: &TableDetail| {
            a.foreign_keys.iter().filter(|k| k.ref_table == b.name).count()
                + b.foreign_keys.iter().filter(|k| k.ref_table == a.name && a.name != b.name).count()
                > 1
                || a.name == b.name
        };
        let mut free = |want: String| {
            let mut name = want.clone();
            let mut i = 2;
            while !taken.insert(name.clone()) {
                name = format!("{want}_{i}");
                i += 1;
            }
            name
        };
        let relation = |owner: &TableDetail, k: &FkDef| format!("{}_{}", owner.name, k.columns.join("_"));
        for k in &t.foreign_keys {
            let Some(to) = tables.iter().find(|x| x.name == k.ref_table && x.schema == k.ref_schema) else {
                n.add(format!("{} points to “{}”, which is not part of the selection, so this relation is missing.", t.name, k.ref_table));
                continue;
            };
            let all = |v: &[String]| v.iter().map(|c| field(c)).collect::<Vec<_>>().join(", ");
            let action =
                |w: &str, a: &Option<String>| a.as_deref().map(|a| format!(", {w}: {}", pascal(&a.to_lowercase()))).unwrap_or_default();
            let label = if many(t, to) { format!("name: \"{}\", ", quote(&relation(t, k))) } else { String::new() };
            let optional = k.columns.iter().any(|c| t.columns.iter().any(|x| &x.name == c && x.nullable));
            let base = if k.columns.len() == 1 { k.columns[0].trim_end_matches("_id").trim_end_matches("Id") } else { &k.ref_table };
            let base = if base == k.columns[0] { format!("{}_{base}", field(&k.ref_table)) } else { field(base) };
            lines.push((
                free(base),
                format!("{}{}", model(to), if optional { "?" } else { "" }),
                format!(
                    "@relation({label}fields: [{}], references: [{}]{}{})",
                    all(&k.columns),
                    all(&k.ref_columns),
                    action("onDelete", &k.on_delete),
                    action("onUpdate", &k.on_update)
                ),
            ));
        }
        for o in tables {
            for k in o.foreign_keys.iter().filter(|k| k.ref_table == t.name && k.ref_schema == t.schema) {
                let one = o.uniques.iter().chain(&o.primary_key).any(|u| u.columns == k.columns);
                let label = if many(o, t) { format!("@relation(name: \"{}\")", quote(&relation(o, k))) } else { String::new() };
                lines.push((free(field(&o.name)), format!("{}{}", model(o), if one { "?" } else { "[]" }), label));
            }
        }
        out.push_str(&format!("\nmodel {} {{\n", model(t)));
        let (w1, w2) = (lines.iter().map(|l| l.0.len()).max().unwrap_or(0), lines.iter().map(|l| l.1.len()).max().unwrap_or(0));
        for (a, b, c) in lines {
            out.push_str(format!("  {a:w1$} {b:w2$} {c}").trim_end());
            out.push('\n');
        }
        let cols = |v: &[String]| v.iter().map(|c| field(c)).collect::<Vec<_>>().join(", ");
        let mut tail = Vec::new();
        match &t.primary_key {
            Some(k) if k.columns.len() > 1 => tail.push(format!("  @@id([{}])", cols(&k.columns))),
            None if t.uniques.is_empty() => {
                n.add(format!("“{}” has neither a primary key nor a unique constraint, so Prisma ignores it.", t.name));
                tail.push("  @@ignore".into());
            }
            _ => {}
        }
        tail.extend(t.uniques.iter().filter(|u| u.columns.len() > 1).map(|u| format!("  @@unique([{}])", cols(&u.columns))));
        for i in t.indexes.iter().filter(|i| !i.constraint && !i.unique) {
            if i.columns.iter().all(|c| t.columns.iter().any(|x| &x.name == c)) {
                tail.push(format!("  @@index([{}], map: \"{}\")", cols(&i.columns), quote(&i.name)));
            } else {
                n.add(format!("The index “{}” uses an expression or an order and was left out.", i.name));
            }
        }
        if !t.checks.is_empty() {
            n.add(format!("The checks of “{}” cannot be expressed in Prisma.", t.name));
        }
        if model(t) != t.name {
            tail.push(format!("  @@map(\"{}\")", quote(&t.name)));
        }
        if !tail.is_empty() {
            out.push_str(&format!("\n{}\n", tail.join("\n")));
        }
        out.push_str("}\n");
    }
    for x in enums {
        out.push_str(&format!("\n{x}"));
    }
    if tables.iter().any(|t| Some(&t.schema) != tables.first().map(|t| &t.schema)) {
        n.add(
            "The tables come from several schemas. Prisma needs `schemas` in the datasource and `@@schema` in each model for that.".into(),
        );
    }
    out
}

// ---- TypeScript ----

fn typescript(e: Engine, tables: &[&TableDetail], n: &mut Notes) -> String {
    let mut out = String::from("// Values as JSON would carry them. Drivers may return other types, for example Date.\n");
    let str_lit = |s: &str| serde_json::to_string(s).unwrap_or_default();
    for t in tables {
        out.push_str(&doc_ts(t.comment.as_deref(), ""));
        out.push_str(&format!("export interface {} {{\n", pascal(&t.name)));
        for c in &t.columns {
            let (k, array) = kind(e, c);
            let ty = match k {
                Kind::Int | Kind::Float => "number".into(),
                Kind::BigInt | Kind::Decimal => {
                    n.add("bigint and numeric values are typed as string, because JavaScript numbers would round them.".into());
                    "string".into()
                }
                Kind::Bool => "boolean".into(),
                Kind::Text | Kind::Uuid | Kind::Date | Kind::Time | Kind::DateTime | Kind::Bytes => "string".into(),
                Kind::Json => "unknown".into(),
                Kind::Enum => c.enum_values.iter().flatten().map(|v| str_lit(v)).collect::<Vec<_>>().join(" | "),
                Kind::Unknown => {
                    unknown(n, t, c, "It is typed as unknown.");
                    "unknown".into()
                }
            };
            let ty = match array {
                true if ty.contains(' ') => format!("({ty})[]"),
                true => format!("{ty}[]"),
                false => ty,
            };
            let name = if plain(&c.name) { c.name.clone() } else { str_lit(&c.name) };
            out.push_str(&doc_ts(c.comment.as_deref(), "  "));
            out.push_str(&format!("  {name}: {ty}{};\n", if c.nullable { " | null" } else { "" }));
        }
        out.push_str("}\n\n");
    }
    out.trim_end().to_string() + "\n"
}
fn doc_ts(c: Option<&str>, pad: &str) -> String {
    c.filter(|c| !c.is_empty()).map(|c| format!("{pad}/** {} */\n", c.replace("*/", "* /").replace('\n', " "))).unwrap_or_default()
}

// ---- Python ----

const PY_WORDS: &[&str] = &[
    "False",
    "None",
    "True",
    "and",
    "as",
    "assert",
    "async",
    "await",
    "break",
    "class",
    "continue",
    "def",
    "del",
    "elif",
    "else",
    "except",
    "finally",
    "for",
    "from",
    "global",
    "if",
    "import",
    "in",
    "is",
    "lambda",
    "nonlocal",
    "not",
    "or",
    "pass",
    "raise",
    "return",
    "try",
    "while",
    "with",
    "yield",
    "metadata",
    "registry",
    "copy",
    "json",
    "schema",
    "validate",
    "dict",
    "construct",
];
fn py_name(s: &str) -> String {
    let base = if plain(s) { s.to_string() } else { snake(s).trim_start_matches('_').to_string() };
    let base = if base.is_empty() || base.starts_with(|c: char| c.is_ascii_digit()) { format!("c_{base}") } else { base };
    if PY_WORDS.contains(&base.as_str()) || base.starts_with("model_") { format!("{base}_") } else { base }
}
fn py_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}
fn py_type(e: Engine, t: &TableDetail, c: &ColumnDef, imports: &mut BTreeSet<&'static str>, n: &mut Notes) -> String {
    let (k, array) = kind(e, c);
    let mut need = |i: &'static str, t: &str| {
        imports.insert(i);
        t.to_string()
    };
    let ty = match k {
        Kind::Int | Kind::BigInt => "int".into(),
        Kind::Float => "float".into(),
        Kind::Decimal => need("from decimal import Decimal", "Decimal"),
        Kind::Bool => "bool".into(),
        Kind::Text => "str".into(),
        Kind::Uuid => need("from uuid import UUID", "UUID"),
        Kind::Json => need("from typing import Any", "Any"),
        Kind::Bytes => "bytes".into(),
        Kind::Date => need("import datetime", "datetime.date"),
        Kind::Time => need("import datetime", "datetime.time"),
        Kind::DateTime => need("import datetime", "datetime.datetime"),
        Kind::Enum => {
            let v = c.enum_values.iter().flatten().map(|v| py_str(v)).collect::<Vec<_>>().join(", ");
            need("from typing import Literal", &format!("Literal[{v}]"))
        }
        Kind::Unknown => {
            unknown(n, t, c, "It is typed as Any.");
            need("from typing import Any", "Any")
        }
    };
    let ty = if array { format!("list[{ty}]") } else { ty };
    if c.nullable { format!("{ty} | None") } else { ty }
}

fn pydantic(e: Engine, tables: &[&TableDetail], n: &mut Notes) -> String {
    let mut imports = BTreeSet::new();
    let mut body = String::new();
    let mut alias = false;
    for t in tables {
        body.push_str(&format!("\n\nclass {}(BaseModel):\n", pascal(&t.name)));
        for c in &t.columns {
            let ty = py_type(e, t, c, &mut imports, n);
            let name = py_name(&c.name);
            let value = match (name != c.name, c.nullable) {
                (true, null) => {
                    alias = true;
                    format!(" = Field({}alias={})", if null { "default=None, " } else { "" }, py_str(&c.name))
                }
                (false, true) => " = None".into(),
                _ => String::new(),
            };
            body.push_str(&format!("    {name}: {ty}{value}\n"));
        }
    }
    imports.insert(if alias { "from pydantic import BaseModel, Field" } else { "from pydantic import BaseModel" });
    imports_text(&imports) + &body
}
fn imports_text(i: &BTreeSet<&'static str>) -> String {
    let (own, std): (Vec<&str>, Vec<&str>) = i.iter().partition(|i| i.contains("pydantic") || i.contains("sqlalchemy"));
    let mut out = String::from("from __future__ import annotations\n\n");
    if !std.is_empty() {
        out.push_str(&format!("{}\n\n", std.join("\n")));
    }
    out + &own.join("\n") + "\n"
}

fn sqlalchemy(e: Engine, tables: &[&TableDetail], n: &mut Notes) -> String {
    let mut imports = BTreeSet::from(["from sqlalchemy.orm import DeclarativeBase, Mapped, mapped_column"]);
    let mut used = BTreeSet::from(["text"]);
    let mut body = String::from("\n\nclass Base(DeclarativeBase):\n    pass\n");
    let mut dialect = false;
    for t in tables {
        body.push_str(&format!("\n\nclass {}(Base):\n    __tablename__ = {}\n", pascal(&t.name), py_str(&t.name)));
        let mut extra: Vec<String> = Vec::new();
        for u in t.uniques.iter().filter(|u| u.columns.len() > 1) {
            used.insert("UniqueConstraint");
            extra.push(format!("UniqueConstraint({})", u.columns.iter().map(|c| py_str(c)).collect::<Vec<_>>().join(", ")));
        }
        for k in t.foreign_keys.iter().filter(|k| k.columns.len() > 1) {
            used.insert("ForeignKeyConstraint");
            let l = k.columns.iter().map(|c| py_str(c)).collect::<Vec<_>>().join(", ");
            let r = k.ref_columns.iter().map(|c| py_str(&format!("{}.{c}", k.ref_table))).collect::<Vec<_>>().join(", ");
            extra.push(format!("ForeignKeyConstraint([{l}], [{r}])"));
        }
        for c in &t.checks {
            used.insert("CheckConstraint");
            extra.push(format!("CheckConstraint({})", py_str(&c.expression)));
        }
        if !extra.is_empty() {
            body.push_str(&format!("    __table_args__ = (\n        {},\n    )\n", extra.join(",\n        ")));
        }
        body.push('\n');
        if t.primary_key.is_none() {
            n.add(format!("“{}” has no primary key, which SQLAlchemy requires. Mark a column yourself.", t.name));
        }
        for c in &t.columns {
            let (k, array) = kind(e, c);
            let (_, size, _) = parse(&c.type_name);
            let ty = py_type(e, t, c, &mut imports, n);
            let name = py_name(&c.name);
            let sized = |a: &str| size.as_ref().map_or(a.to_string(), |s| format!("{a}({})", s.replace(',', ", ")));
            let (class, sql) = match k {
                Kind::Int => ("Integer", "Integer".into()),
                Kind::BigInt => ("BigInteger", "BigInteger".into()),
                Kind::Float => ("Float", "Float".into()),
                Kind::Decimal => ("Numeric", sized("Numeric")),
                Kind::Bool => ("Boolean", "Boolean".into()),
                Kind::Text if size.is_some() => ("String", sized("String")),
                Kind::Text => ("Text", "Text".into()),
                Kind::Uuid => ("Uuid", "Uuid".into()),
                Kind::Json if c.type_name == "jsonb" => {
                    dialect = true;
                    ("text", "JSONB".into())
                }
                Kind::Json => ("JSON", "JSON".into()),
                Kind::Bytes => ("LargeBinary", "LargeBinary".into()),
                Kind::Date => ("Date", "Date".into()),
                Kind::Time => ("Time", "Time".into()),
                Kind::DateTime if c.type_name.contains("with time zone") => ("DateTime", "DateTime(timezone=True)".into()),
                Kind::DateTime => ("DateTime", "DateTime".into()),
                Kind::Enum => {
                    let v = c.enum_values.iter().flatten().map(|v| py_str(v)).collect::<Vec<_>>().join(", ");
                    let id = if e == Engine::Postgres { parse_name(&c.type_name).to_string() } else { format!("{}_{}", t.name, c.name) };
                    ("Enum", format!("Enum({v}, name={})", py_str(&id)))
                }
                Kind::Unknown => ("Text", "Text".into()),
            };
            used.insert(class);
            let sql = if array {
                used.insert("ARRAY");
                format!("ARRAY({sql})")
            } else {
                sql
            };
            let mut args = Vec::new();
            if name != c.name {
                args.push(py_str(&c.name));
            }
            args.push(sql);
            for f in t.foreign_keys.iter().filter(|f| f.columns == [c.name.clone()]) {
                used.insert("ForeignKey");
                let del = f.on_delete.as_ref().map(|d| format!(", ondelete={}", py_str(d))).unwrap_or_default();
                args.push(format!(
                    "ForeignKey({}{del})",
                    py_str(&format!("{}.{}", f.ref_table, f.ref_columns.first().map_or("id", String::as_str)))
                ));
            }
            if t.primary_key.as_ref().is_some_and(|p| p.columns.contains(&c.name)) {
                args.push("primary_key=True".into());
            }
            if t.uniques.iter().any(|u| u.columns == [c.name.clone()]) {
                args.push("unique=True".into());
            }
            if c.identity.is_some() || c.default.as_deref().is_some_and(|d| d.starts_with("nextval(")) {
                args.push("autoincrement=True".into());
            } else if let Some(g) = &c.generated {
                used.insert("Computed");
                args.push(format!("Computed({})", py_str(g)));
            } else if let Some(d) = &c.default {
                args.push(format!("server_default=text({})", py_str(d)));
            }
            body.push_str(&format!("    {name}: Mapped[{ty}] = mapped_column({})\n", args.join(", ")));
        }
    }
    if tables.iter().any(|t| t.foreign_keys.iter().any(|k| !tables.iter().any(|x| x.name == k.ref_table))) {
        n.add("Some foreign keys point to tables that are not part of the selection.".into());
    }
    let mut own = format!("from sqlalchemy import {}\n", used.into_iter().collect::<Vec<_>>().join(", "));
    if dialect {
        own.push_str("from sqlalchemy.dialects.postgresql import JSONB\n");
    }
    let head = imports_text(&imports);
    head.replacen("from sqlalchemy.orm", &format!("{own}from sqlalchemy.orm"), 1) + &body
}

// ---- queries ----

fn queries(e: Engine, tables: &[&TableDetail]) -> String {
    let mut out = String::new();
    for t in tables {
        let table = qualified(e, &t.schema, &t.name);
        let mark = |n: usize| match e {
            Engine::Postgres => format!("${n}"),
            _ => "?".into(),
        };
        let all: Vec<String> = t.columns.iter().map(|c| c.name.clone()).collect();
        let given: Vec<String> = t
            .columns
            .iter()
            .filter(|c| c.generated.is_none() && c.identity.is_none() && !c.default.as_deref().is_some_and(|d| d.starts_with("nextval(")))
            .map(|c| c.name.clone())
            .collect();
        let key: Vec<String> = t.primary_key.as_ref().or(t.uniques.first()).map(|k| k.columns.clone()).unwrap_or_default();
        let cond = |from: usize| {
            key.iter().enumerate().map(|(n, k)| format!("{} = {}", ident(e, k), mark(from + n))).collect::<Vec<_>>().join(" AND ")
        };
        out.push_str(&format!("-- {}\nSELECT {}\nFROM {table}\nLIMIT 50;\n\n", t.name, list(e, &all)));
        let marks = (1..=given.len()).map(mark).collect::<Vec<_>>().join(", ");
        let back = if e == Engine::Postgres || e == Engine::Sqlite { "\nRETURNING *" } else { "" };
        if !given.is_empty() {
            out.push_str(&format!("INSERT INTO {table} ({})\nVALUES ({marks}){back};\n\n", list(e, &given)));
        }
        if key.is_empty() {
            out.push_str("-- Without a key there is no safe example for UPDATE and DELETE.\n\n");
            continue;
        }
        out.push_str(&format!("SELECT {}\nFROM {table}\nWHERE {};\n\n", list(e, &all), cond(1)));
        let rest: Vec<&String> = given.iter().filter(|c| !key.contains(c)).collect();
        if !rest.is_empty() {
            let set =
                rest.iter().enumerate().map(|(n, c)| format!("{} = {}", ident(e, c), mark(n + 1))).collect::<Vec<_>>().join(",\n    ");
            out.push_str(&format!("UPDATE {table}\nSET {set}\nWHERE {};\n\n", cond(rest.len() + 1)));
        }
        out.push_str(&format!("DELETE FROM {table}\nWHERE {};\n\n", cond(1)));
        for k in &t.foreign_keys {
            let on = k
                .columns
                .iter()
                .zip(&k.ref_columns)
                .map(|(a, b)| format!("b.{} = a.{}", ident(e, b), ident(e, a)))
                .collect::<Vec<_>>()
                .join(" AND ");
            out.push_str(&format!(
                "SELECT a.*, b.*\nFROM {table} AS a\nJOIN {} AS b ON {on};\n\n",
                qualified(e, &k.ref_schema, &k.ref_table)
            ));
        }
    }
    out.trim_end().to_string() + "\n"
}

/// Connection settings for common tools. The password is always a placeholder.
pub fn connection_templates(p: &Profile) -> Vec<(&'static str, String)> {
    let url = p.url_template();
    let sh = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let py = |s: &str| serde_json::to_string(s).unwrap_or_default();
    let mut out = vec![("URL", url.clone()), (".env", format!("DATABASE_URL=\"{}\"", url.replace('"', "\\\"")))];
    match p.engine {
        Engine::Postgres => {
            out.push(("psql", format!("psql {}", sh(&url.replace(":<password>", "")))));
            out.push((
                "Node.js (pg)",
                "import pg from \"pg\";\nconst pool = new pg.Pool({ connectionString: process.env.DATABASE_URL });".to_string(),
            ));
            out.push(("Python (psycopg)", "import os, psycopg\nconn = psycopg.connect(os.environ[\"DATABASE_URL\"])".into()));
            out.push(("SQLAlchemy", url.replacen("postgresql://", "postgresql+psycopg://", 1)));
            out.push(("JDBC", format!("jdbc:postgresql://{}:{}/{}", p.host, p.port, p.database)));
        }
        Engine::Mysql | Engine::Mariadb => {
            out.push(("mysql", format!("mysql -h {} -P {} -u {} -p {}", sh(&p.host), p.port, sh(&p.username), sh(&p.database))));
            out.push((
                "Node.js (mysql2)",
                "import mysql from \"mysql2/promise\";\nconst conn = await mysql.createConnection(process.env.DATABASE_URL);".into(),
            ));
            out.push(("SQLAlchemy", url.split('?').next().unwrap_or_default().replacen("mysql://", "mysql+pymysql://", 1)));
            out.push((
                "JDBC",
                format!("jdbc:{}://{}:{}/{}", if p.engine == Engine::Mariadb { "mariadb" } else { "mysql" }, p.host, p.port, p.database),
            ));
        }
        Engine::Sqlite => {
            out.push(("sqlite3", format!("sqlite3 {}", sh(&p.file))));
            out.push(("Python", format!("import sqlite3\nconn = sqlite3.connect({})", py(&p.file))));
            out.push(("SQLAlchemy", format!("sqlite:///{}", p.file)));
        }
        Engine::Redis => {
            out.push((
                "redis-cli",
                format!("redis-cli -h {} -p {}{} --askpass", sh(&p.host), p.port, if url.starts_with("rediss") { " --tls" } else { "" }),
            ));
            out.push((
                "Node.js (redis)",
                "import { createClient } from \"redis\";\nconst client = createClient({ url: process.env.DATABASE_URL });".into(),
            ));
        }
        Engine::Mongodb => {
            out.push(("mongosh", format!("mongosh {}", sh(&url.replace(":<password>", "")))));
            out.push((
                "Node.js (mongodb)",
                "import { MongoClient } from \"mongodb\";\nconst client = new MongoClient(process.env.DATABASE_URL);".into(),
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(n: &str, t: &str, nullable: bool) -> ColumnDef {
        ColumnDef { name: n.into(), type_name: t.into(), nullable, ..Default::default() }
    }
    fn sample() -> Vec<TableDetail> {
        let users = TableDetail {
            schema: "public".into(),
            name: "users".into(),
            kind: "table".into(),
            columns: vec![
                ColumnDef { identity: Some("always".into()), ..col("id", "bigint", false) },
                col("full name", "character varying(80)", true),
                ColumnDef { enum_values: Some(vec!["a".into(), "b c".into()]), ..col("mood", "mood", false) },
                col("tags", "text[]", false),
                col("place", "point", true),
                ColumnDef { default: Some("now()".into()), ..col("class", "timestamp with time zone", false) },
            ],
            primary_key: Some(KeyDef { name: None, columns: vec!["id".into()] }),
            ..Default::default()
        };
        let pets = TableDetail {
            name: "pets".into(),
            columns: vec![col("id", "uuid", false), col("owner_id", "bigint", true)],
            foreign_keys: vec![FkDef {
                columns: vec!["owner_id".into()],
                ref_schema: "public".into(),
                ref_table: "users".into(),
                ref_columns: vec!["id".into()],
                on_delete: Some("SET NULL".into()),
                ..Default::default()
            }],
            ..users.clone()
        };
        vec![users, pets]
    }

    #[test]
    fn prisma_models() {
        let c = generate(Engine::Postgres, Target::Prisma, &sample());
        for part in [
            "id        BigInt                @id @default(autoincrement())",
            "@map(\"full name\") @db.VarChar(80)",
            "Unsupported(\"point\")?",
            "owner    Users?  @relation(fields: [owner_id], references: [id], onDelete: SetNull)",
            "pets      Pets[]",
            "enum Mood {\n  a\n  b_c @map(\"b c\")\n\n  @@map(\"mood\")\n}",
            "@@map(\"users\")",
        ] {
            assert!(c.text.contains(part), "{part}\n{}", c.text);
        }
        assert_eq!(c.notes.len(), 1, "{:?}", c.notes);
    }

    #[test]
    fn typed_models() {
        let ts = generate(Engine::Postgres, Target::Typescript, &sample()).text;
        assert!(ts.contains("export interface Users {\n  id: string;\n  \"full name\": string | null;\n  mood: \"a\" | \"b c\";\n  tags: string[];\n  place: unknown | null;"), "{ts}");
        let py = generate(Engine::Postgres, Target::Python, &sample()).text;
        for part in [
            "full_name: str | None = Field(default=None, alias=\"full name\")",
            "class_: datetime.datetime = Field(alias=\"class\")",
            "mood: Literal[\"a\", \"b c\"]",
        ] {
            assert!(py.contains(part), "{py}");
        }
        let sa = generate(Engine::Postgres, Target::Sqlalchemy, &sample()).text;
        assert!(
            sa.contains("owner_id: Mapped[int | None] = mapped_column(BigInteger, ForeignKey(\"users.id\", ondelete=\"SET NULL\"))"),
            "{sa}"
        );
    }

    #[test]
    fn example_queries_are_parameterized() {
        let q = generate(Engine::Postgres, Target::Queries, &sample()[1..]).text;
        assert!(q.contains("UPDATE \"public\".\"pets\"\nSET \"owner_id\" = $1\nWHERE \"id\" = $2;"), "{q}");
    }

    #[test]
    fn templates_have_placeholders() {
        let (p, _) = Profile::from_url("postgres://u:topsecret@h.example/db").unwrap();
        let all = connection_templates(&p);
        assert!(all.iter().all(|t| !t.1.contains("topsecret")));
        assert!(all.iter().any(|t| t.1.contains("<password>")));
    }
}
