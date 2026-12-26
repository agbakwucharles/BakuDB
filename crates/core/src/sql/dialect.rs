//! Quoting. Generated SQL never contains an identifier or literal that did not pass through here.

use crate::{
    error::{Error, Result},
    model::{Cell, Engine, hex},
};

pub fn ident(e: Engine, name: &str) -> String {
    if e.is_mysql() { format!("`{}`", name.replace('`', "``")) } else { format!("\"{}\"", name.replace('"', "\"\"")) }
}

pub fn qualified(e: Engine, schema: &str, name: &str) -> String {
    if schema.is_empty() { ident(e, name) } else { format!("{}.{}", ident(e, schema), ident(e, name)) }
}

pub fn list(e: Engine, names: &[String]) -> String {
    names.iter().map(|n| ident(e, n)).collect::<Vec<_>>().join(", ")
}

/// A text literal that reads the same whatever the server's escape settings are.
pub fn literal(e: Engine, s: &str) -> String {
    let quoted = s.replace('\'', "''");
    match e {
        Engine::Postgres if s.contains('\\') => format!("E'{}'", quoted.replace('\\', "\\\\")),
        // With NO_BACKSLASH_ESCAPES a doubled backslash would change the value, so hex is used.
        _ if e.is_mysql() && s.contains('\\') => format!("CONVERT(0x{} USING utf8mb4)", hex(s.as_bytes())),
        _ => format!("'{quoted}'"),
    }
}

pub fn cell_literal(e: Engine, c: &Cell) -> String {
    match c {
        Cell::Null => "NULL".into(),
        Cell::Text(s) => literal(e, s),
        Cell::Bytes(b) if e == Engine::Postgres => format!("'\\x{}'::bytea", hex(b)),
        Cell::Bytes(b) => format!("X'{}'", hex(b)),
    }
}

/// Names come from the interface, so characters no server accepts are refused early.
pub fn check_name(name: &str) -> Result<()> {
    if name.trim().is_empty() {
        return Err(Error::invalid("A name is required."));
    }
    if name.contains('\0') {
        return Err(Error::invalid("A name cannot contain a zero byte."));
    }
    Ok(())
}
