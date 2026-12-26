//! File logger with credential redaction and single-file rotation.

use bakudb_core::{
    model::Engine,
    sql::lex::{Tok, tokens},
};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
const KEYS: &[&str] = &["password", "passwd", "passphrase", "secret", "token", "authorization", "api_key", "apikey"];

/// Mask values that follow a sensitive key, and drop anything that looks like key material.
pub fn redact(input: &str) -> String {
    if input.contains("PRIVATE KEY") {
        return "[redacted private key material]".into();
    }
    let input = &credentials_in_urls(input);
    let lower = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;
    'scan: while pos < input.len() {
        for key in KEYS {
            if !lower[pos..].starts_with(key) {
                continue;
            }
            let mut i = pos + key.len();
            while i < bytes.len() && matches!(bytes[i], b'"' | b'\'' | b' ') {
                i += 1;
            }
            if i >= bytes.len() || !matches!(bytes[i], b'=' | b':') {
                continue;
            }
            i += 1;
            while i < bytes.len() && bytes[i] == b' ' {
                i += 1;
            }
            out.push_str(&input[pos..i]);
            out.push_str("[redacted]");
            // An authorization value spans words ("Bearer abc"), so drop the rest of the line.
            if *key == "authorization" {
                return out;
            }
            if i < bytes.len() && matches!(bytes[i], b'"' | b'\'') {
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                i = (i + 1).min(bytes.len());
            } else {
                while i < bytes.len() && !matches!(bytes[i], b' ' | b',' | b'}' | b'&' | b'\n') {
                    i += 1;
                }
            }
            pos = i;
            continue 'scan;
        }
        let ch = input[pos..].chars().next().unwrap_or_default();
        out.push(ch);
        pos += ch.len_utf8();
    }
    out
}

/// `scheme://user:password@host` keeps everything but the password.
fn credentials_in_urls(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(n) = rest.find("://") {
        let (head, tail) = rest.split_at(n + 3);
        out.push_str(head);
        let end = tail.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'')).unwrap_or(tail.len());
        match (tail[..end].find(':'), tail[..end].rfind('@')) {
            (Some(colon), Some(at)) if colon < at => {
                out.push_str(&tail[..=colon]);
                out.push_str("[redacted]");
                rest = &tail[at..];
            }
            _ => rest = tail,
        }
    }
    out + rest
}

/// Replaces the text after `PASSWORD` and `IDENTIFIED BY` in a statement.
pub fn redact_sql(engine: Engine, sql: &str) -> String {
    let toks: Vec<_> = tokens(engine, sql);
    let mut out = String::with_capacity(sql.len());
    let mut armed = false;
    for t in toks {
        let w = &sql[t.start..t.end];
        match t.kind {
            Tok::Word => armed = matches!(w.to_ascii_uppercase().as_str(), "PASSWORD" | "BY"),
            Tok::Str if armed => {
                out.push_str("'[redacted]'");
                armed = false;
                continue;
            }
            Tok::Space | Tok::Comment => {}
            // `PASSWORD('x')` and `PASSWORD = 'x'`
            _ => armed &= matches!(w, "(" | "="),
        }
        out.push_str(w);
    }
    out
}

struct FileLogger {
    path: PathBuf,
    file: Mutex<Option<File>>,
}

fn open(path: &Path) -> Option<File> {
    OpenOptions::new().create(true).append(true).open(path).ok()
}

impl log::Log for FileLogger {
    fn enabled(&self, m: &log::Metadata) -> bool {
        // Protocol crates log packet contents at debug, so only their warnings are kept.
        m.target().starts_with("bakudb") || m.level() <= log::Level::Warn
    }
    fn log(&self, r: &log::Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let now = time::OffsetDateTime::now_utc();
        let now = now.replace_nanosecond(now.nanosecond() / 1_000_000 * 1_000_000).unwrap_or(now);
        let line = format!(
            "{} {:5} {} {}\n",
            now.format(&time::format_description::well_known::Rfc3339).unwrap_or_default(),
            r.level(),
            r.target(),
            redact(&r.args().to_string()).replace('\n', "\\n")
        );
        let mut guard = self.file.lock().unwrap_or_else(|p| p.into_inner());
        if guard.as_ref().and_then(|f| f.metadata().ok()).is_some_and(|m| m.len() > MAX_LOG_BYTES) {
            *guard = None;
            let _ = std::fs::rename(&self.path, self.path.with_extension("log.1"));
            *guard = open(&self.path);
        }
        if let Some(f) = guard.as_mut() {
            let _ = f.write_all(line.as_bytes());
        }
    }
    fn flush(&self) {}
}

pub fn init(dir: &Path, level: &str) {
    let _ = std::fs::create_dir_all(dir);
    let path = dir.join("bakudb.log");
    let logger = FileLogger { file: Mutex::new(open(&path)), path };
    let _ = log::set_boxed_logger(Box::new(logger));
    set_level(level);
}

pub fn set_level(level: &str) {
    log::set_max_level(level.parse().unwrap_or(log::LevelFilter::Info));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_values() {
        assert_eq!(redact("password=hunter2 ok"), "password=[redacted] ok");
        assert_eq!(redact(r#"{"token": "a b", "x":1}"#), r#"{"token": [redacted], "x":1}"#);
        assert!(!redact("Authorization: Bearer abc").contains("abc"));
        assert!(!redact("-----BEGIN OPENSSH PRIVATE KEY-----\nzzz").contains("zzz"));
        assert_eq!(redact("héllo password rejected"), "héllo password rejected");
        assert_eq!(redact("no route to postgres://u:p@ss:w@h/db (x)"), "no route to postgres://u:[redacted]@h/db (x)");
        assert_eq!(redact("postgres://u@h:5/db"), "postgres://u@h:5/db");
    }

    #[test]
    fn redacts_statements() {
        assert_eq!(
            redact_sql(Engine::Postgres, "ALTER ROLE a PASSWORD 'x''y' LOGIN; SELECT 'z'"),
            "ALTER ROLE a PASSWORD '[redacted]' LOGIN; SELECT 'z'"
        );
        assert_eq!(redact_sql(Engine::Mysql, "CREATE USER a IDENTIFIED BY \"pw\""), "CREATE USER a IDENTIFIED BY '[redacted]'");
        assert_eq!(
            redact_sql(Engine::Postgres, "select x order by 'a'"),
            "select x order by '[redacted]'",
            "too much is better than too little"
        );
    }
}
