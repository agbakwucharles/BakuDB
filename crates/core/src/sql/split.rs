//! Splits scripts into statements and describes each one.
//!
//! The description is a best effort. A `SELECT` can call a function that writes, so nothing here
//! proves that a statement is read-only.

use super::{
    dialect::literal,
    lex::{Tok, Token, tokens},
};
use crate::{
    error::{Error, Result},
    model::Engine,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, ops::Range};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Class {
    Read,
    Write,
    Ddl,
    /// BEGIN, COMMIT, SAVEPOINT and similar
    Transaction,
    /// SET, USE, DISCARD
    Session,
    Other,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Statement {
    pub text: String,
    /// Offsets in UTF-16 units, as the editor counts them. `end` includes the terminator.
    pub start: usize,
    pub end: usize,
    /// First keywords, in upper case
    pub verb: String,
    pub class: Class,
    pub params: Vec<String>,
    pub warnings: Vec<String>,
    /// A string or comment was not closed.
    pub incomplete: bool,
    /// The delimiter was found, so nothing more belongs to this statement.
    pub terminated: bool,
}

fn compound_kind(e: Engine, words: &[String]) -> bool {
    if words.first().map(String::as_str) != Some("CREATE") {
        return false;
    }
    let has = |names: &[&str]| words.iter().skip(1).take(8).any(|w| names.contains(&w.as_str()));
    match e {
        Engine::Postgres => has(&["FUNCTION", "PROCEDURE"]),
        Engine::Sqlite => has(&["TRIGGER"]),
        _ => has(&["FUNCTION", "PROCEDURE", "TRIGGER", "EVENT"]),
    }
}

/// Byte ranges of the statements, without terminators, and the offset after each terminator.
fn ranges(e: Engine, s: &str) -> Vec<(Range<usize>, usize)> {
    let toks = tokens(e, s);
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut last = 0;
    let mut words: Vec<String> = Vec::new();
    let (mut parens, mut block) = (0i32, 0i32);
    let mut delimiter = String::from(";");
    let mut skip_to = 0;
    let mut n = 0;
    let next_word = |from: usize| -> Option<String> {
        let t = toks[from..].iter().find(|t| !matches!(t.kind, Tok::Space | Tok::Comment))?;
        Some(s[t.start..t.end].to_uppercase())
    };
    let mut anonymous = false;
    while n < toks.len() {
        let t = toks[n];
        n += 1;
        if t.start < skip_to {
            continue;
        }
        let text = &s[t.start..t.end];
        // The mysql client's DELIMITER command. The server never sees it.
        if e.is_mysql() && start.is_none() && t.kind == Tok::Word && text.eq_ignore_ascii_case("delimiter") {
            let eol = s[t.end..].find('\n').map_or(s.len(), |x| t.end + x);
            let d = s[t.end..eol].trim();
            if !d.is_empty() {
                delimiter = d.to_string();
            }
            skip_to = eol;
            continue;
        }
        let ends = if delimiter == ";" {
            text == ";" && t.kind == Tok::Symbol && block <= 0 && (e != Engine::Postgres || parens <= 0)
        } else {
            !matches!(t.kind, Tok::Str | Tok::QuotedIdent | Tok::Comment) && s[t.start..].starts_with(&delimiter)
        };
        if ends {
            let after = t.start + delimiter.len();
            if let Some(b) = start.take() {
                out.push((b..last, after));
            }
            skip_to = after;
            (parens, block, anonymous) = (0, 0, false);
            words.clear();
            continue;
        }
        if matches!(t.kind, Tok::Space | Tok::Comment) {
            continue;
        }
        start.get_or_insert(t.start);
        last = t.end;
        match text {
            "(" => parens += 1,
            ")" => parens -= 1,
            _ => {}
        }
        if t.kind == Tok::Word {
            let w = text.to_uppercase();
            let before = words.last().cloned().unwrap_or_default();
            words.push(w.clone());
            let next = next_word(n).unwrap_or_default();
            // MariaDB also runs a block outside of routines.
            anonymous |= e == Engine::Mariadb && words.len() == 1 && w == "BEGIN" && next == "NOT";
            if anonymous || compound_kind(e, &words) {
                match w.as_str() {
                    "BEGIN" if e == Engine::Postgres => block += i32::from(next == "ATOMIC"),
                    "BEGIN" => block += 1,
                    "CASE" if block > 0 && before != "END" => block += 1,
                    "IF" if e.is_mysql() && block > 0 && before != "END" && next != "(" && !matches!(next.as_str(), "NOT" | "EXISTS") => {
                        block += 1
                    }
                    // `IF (a > b) THEN` and `IF(a, b, c)` differ only after the closing parenthesis.
                    "IF" if e.is_mysql() && block > 0 && before != "END" && next != "EXISTS" => {
                        block += i32::from(if_statement(s, &toks[n..]))
                    }
                    "LOOP" | "WHILE" | "REPEAT" if e.is_mysql() && block > 0 && before != "END" && next != "(" => block += 1,
                    "WHILE" if e.is_mysql() && block > 0 && before != "END" => block += 1,
                    "END" if block > 0 => block -= 1,
                    _ => {}
                }
                if before == "END"
                    && matches!(w.as_str(), "IF" | "CASE" | "LOOP" | "WHILE" | "REPEAT")
                    && let Some(x) = words.last_mut()
                {
                    *x = format!("END {w}");
                }
            }
        }
    }
    if let Some(b) = start {
        out.push((b..last, last));
    }
    out
}

/// Looks for THEN before the next semicolon.
fn if_statement(s: &str, toks: &[Token]) -> bool {
    let mut depth = 0;
    for t in toks.iter().filter(|t| !matches!(t.kind, Tok::Space | Tok::Comment)) {
        match &s[t.start..t.end] {
            "(" => depth += 1,
            ")" => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            ";" => return false,
            "," if depth == 0 => return false,
            w if depth == 0 && w.eq_ignore_ascii_case("then") => return true,
            _ => {}
        }
    }
    false
}

pub fn split(e: Engine, script: &str) -> Vec<Statement> {
    // Both offsets only move forward, so one pass converts them.
    let (mut byte, mut utf16) = (0, 0);
    let mut to_utf16 = |to: usize| {
        utf16 += script[byte..to].encode_utf16().count();
        byte = to;
        utf16
    };
    ranges(e, script)
        .into_iter()
        .map(|(r, after)| {
            let (start, end) = (to_utf16(r.start), to_utf16(after));
            let terminated = after > r.end;
            Statement { terminated, ..describe(e, script[r].to_string(), start, end) }
        })
        .collect()
}

fn describe(e: Engine, text: String, start: usize, end: usize) -> Statement {
    let toks = tokens(e, &text);
    let mut params: Vec<String> = Vec::new();
    let mut positional = 0;
    // Words outside parentheses, with a flag for the ones inside
    let mut words: Vec<(String, i32)> = Vec::new();
    let mut depth = 0;
    let mut assigns = false;
    for t in &toks {
        let s = &text[t.start..t.end];
        match t.kind {
            Tok::Param => {
                let name = if s == "?" {
                    positional += 1;
                    format!("?{positional}")
                } else {
                    s.to_string()
                };
                if !params.contains(&name) {
                    params.push(name);
                }
            }
            Tok::Word => words.push((s.to_uppercase(), depth)),
            Tok::Symbol => match s {
                "(" => depth += 1,
                ")" => depth -= 1,
                "=" => assigns = true,
                _ => {}
            },
            _ => {}
        }
    }
    let (class, warnings) = classify(e, &words, assigns);
    let verb = verb(&words);
    // Routine bodies use names that look like parameters.
    if class == Class::Ddl {
        params.clear();
    }
    Statement { start, end, verb, class, params, warnings, incomplete: toks.iter().any(|t| t.open), terminated: false, text }
}

fn verb(words: &[(String, i32)]) -> String {
    let w = |n: usize| words.get(n).map_or("", |w| w.0.as_str());
    match w(0) {
        "CREATE" | "DROP" | "ALTER" => {
            let skip = ["OR", "REPLACE", "UNIQUE", "TEMP", "TEMPORARY", "UNLOGGED", "GLOBAL", "LOCAL", "RECURSIVE", "VIRTUAL"];
            let object = words.iter().skip(1).map(|w| w.0.as_str()).find(|w| !skip.contains(w)).unwrap_or("");
            format!("{} {object}", w(0)).trim().to_string()
        }
        "ROLLBACK" if words.iter().any(|w| w.0 == "TO") => "ROLLBACK TO".into(),
        first => first.to_string(),
    }
}

fn classify(e: Engine, words: &[(String, i32)], assigns: bool) -> (Class, Vec<String>) {
    let has = |name: &str| words.iter().any(|w| w.0 == name);
    let top = |name: &str| words.iter().any(|w| w.0 == name && w.1 <= 0);
    let mut warn = Vec::new();
    let first = words.first().map_or("", |w| w.0.as_str());
    let class = match first {
        "SELECT" | "VALUES" | "TABLE" | "SHOW" | "DESCRIBE" | "DESC" | "FETCH" | "WITH" => {
            // A data-modifying common table expression, or SELECT INTO, writes.
            let writes = first == "WITH" && ["INSERT", "UPDATE", "DELETE", "MERGE"].iter().any(|k| modifies(words, k));
            if writes || (matches!(first, "SELECT" | "WITH") && top("INTO")) { Class::Write } else { Class::Read }
        }
        "EXPLAIN" => {
            if has("ANALYZE") || has("ANALYSE") {
                let skip = |w: &&(String, i32)| w.1 <= 0 && !matches!(w.0.as_str(), "EXPLAIN" | "ANALYZE" | "ANALYSE" | "VERBOSE");
                let inner: Vec<_> = words.iter().skip_while(|w| !skip(w)).cloned().collect();
                warn.push("EXPLAIN ANALYZE runs the statement it explains.".into());
                classify(e, &inner, false).0
            } else {
                Class::Read
            }
        }
        "PRAGMA" => {
            if assigns {
                Class::Session
            } else {
                Class::Read
            }
        }
        "INSERT" | "MERGE" | "REPLACE" | "COPY" | "LOAD" | "CALL" | "DO" | "REFRESH" | "LOCK" | "EXECUTE" | "IMPORT" | "HANDLER" => {
            Class::Write
        }
        "UPDATE" | "DELETE" => {
            if !top("WHERE") {
                let what = if first == "UPDATE" { "changes" } else { "deletes" };
                warn.push(format!("This {first} has no WHERE clause, so it {what} every row of the table."));
            }
            Class::Write
        }
        "CREATE" | "ALTER" | "DROP" | "TRUNCATE" | "COMMENT" | "GRANT" | "REVOKE" | "RENAME" | "REINDEX" | "CLUSTER" | "SECURITY"
        | "REASSIGN" => {
            match first {
                "DROP" => warn.push("DROP removes the object and everything stored in it.".into()),
                "REASSIGN" => warn.push("REASSIGN changes the owner of many objects at once.".into()),
                "TRUNCATE" => warn.push("TRUNCATE deletes every row of the table.".into()),
                "ALTER" if top("DROP") => warn.push("This ALTER statement removes something, which can lose data.".into()),
                _ => {}
            }
            if e.is_mysql() {
                warn.push(format!("{} commits the open transaction and cannot be rolled back.", e.label()));
            }
            Class::Ddl
        }
        "BEGIN" | "START" | "COMMIT" | "END" | "ROLLBACK" | "ABORT" | "SAVEPOINT" | "RELEASE" => Class::Transaction,
        "PREPARE" if words.get(1).is_some_and(|w| w.0 == "TRANSACTION") => Class::Transaction,
        "SET" | "RESET" | "USE" | "DISCARD" | "PREPARE" | "DEALLOCATE" | "LISTEN" | "UNLISTEN" | "ATTACH" | "DETACH" | "DECLARE"
        | "CLOSE" => Class::Session,
        "VACUUM" | "ANALYZE" | "CHECKPOINT" | "OPTIMIZE" | "FLUSH" | "KILL" | "NOTIFY" => Class::Write,
        _ => Class::Other,
    };
    (class, warn)
}

/// `UPDATE` in `FOR UPDATE` and `DELETE` in `ON DELETE` do not modify anything here.
fn modifies(words: &[(String, i32)], keyword: &str) -> bool {
    words.iter().enumerate().any(|(n, w)| w.0 == keyword && (n == 0 || !matches!(words[n - 1].0.as_str(), "FOR" | "ON" | "KEY")))
}

/// What a read-only profile refuses to send. The server-side setting is the real protection where it exists.
pub fn blocked_when_read_only(s: &Statement) -> bool {
    let t = s.text.to_uppercase();
    match s.class {
        Class::Write | Class::Ddl | Class::Other => true,
        Class::Transaction => t.contains("WRITE"),
        Class::Session => {
            t.contains("READ_ONLY")
                || t.contains("WRITE")
                || t.contains("QUERY_ONLY")
                || s.verb == "ATTACH"
                || s.verb == "PRAGMA"
                || s.verb == "PREPARE"
        }
        Class::Read => false,
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParamValue {
    pub value: Option<String>,
    /// Written without quotes after it was checked to be a number or a Boolean
    #[serde(default)]
    pub bare: bool,
}

fn is_bare(v: &str) -> bool {
    v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("false") || {
        let d = v.strip_prefix('-').unwrap_or(v);
        d.starts_with(|c: char| c.is_ascii_digit() || c == '.')
            && d.contains(|c: char| c.is_ascii_digit())
            && d.parse::<f64>().is_ok()
            && d.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'))
    }
}

/// Replaces parameters with quoted literals, at the token level, so strings and comments stay as they are.
pub fn bind_params(e: Engine, text: &str, values: &HashMap<String, ParamValue>) -> Result<String> {
    let mut out = String::with_capacity(text.len());
    let mut positional = 0;
    for t in tokens(e, text) {
        let s = &text[t.start..t.end];
        if t.kind != Tok::Param {
            out.push_str(s);
            continue;
        }
        let name = if s == "?" {
            positional += 1;
            format!("?{positional}")
        } else {
            s.to_string()
        };
        let v = values.get(&name).ok_or_else(|| Error::invalid(format!("The parameter {name} has no value.")))?;
        match &v.value {
            None => out.push_str("NULL"),
            Some(x) if v.bare => {
                if !is_bare(x) {
                    return Err(Error::invalid(format!("{name}: “{x}” is not a number or a Boolean.")));
                }
                // A space keeps `a-:n` with a negative value from becoming a comment.
                out.push(' ');
                out.push_str(x);
            }
            Some(x) if x.contains('\0') => return Err(Error::invalid(format!("{name} contains a zero byte."))),
            Some(x) => out.push_str(&literal(e, x)),
        }
    }
    Ok(out)
}

/// Checks a condition typed by the user before it is placed inside a generated query.
pub fn check_expression(e: Engine, expr: &str) -> Result<()> {
    let mut depth = 0;
    for t in tokens(e, expr) {
        let s = &expr[t.start..t.end];
        if t.open {
            return Err(Error::invalid("The filter has an unclosed string or comment."));
        }
        match (t.kind, s) {
            (Tok::Symbol, ";") => return Err(Error::invalid("The filter must be one condition, without a semicolon.")),
            (Tok::Symbol, "(") => depth += 1,
            (Tok::Symbol, ")") => {
                depth -= 1;
                if depth < 0 {
                    return Err(Error::invalid("The filter has a closing parenthesis without an opening one."));
                }
            }
            (Tok::Param, _) => return Err(Error::invalid("The filter cannot contain parameters.")),
            _ => {}
        }
    }
    if depth == 0 { Ok(()) } else { Err(Error::invalid("The filter has an unclosed parenthesis.")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Engine::*;

    fn texts(e: Engine, s: &str) -> Vec<String> {
        split(e, s).into_iter().map(|s| s.text).collect()
    }

    #[test]
    fn semicolons_inside_strings_comments_and_bodies() {
        assert_eq!(texts(Postgres, "select ';' ; select 2 -- ; no\n; /* ; */"), ["select ';'", "select 2"]);
        assert_eq!(texts(Postgres, "select 'it''s;' ; select E'a\\';b'; select 1"), ["select 'it''s;'", "select E'a\\';b'", "select 1"]);
        assert_eq!(texts(Postgres, r#"select "a;b"; /* a /* nested; */ ; */ select 1"#), [r#"select "a;b""#, "select 1"]);
        let f = "create function f() returns int as $x$ begin; return 1; $$ ; end $x$ language plpgsql";
        assert_eq!(texts(Postgres, &format!("{f}; select 1")), [f, "select 1"]);
        let atomic = "create function f(a int) returns int begin atomic select case when a=1 then 2 end; select 2; end";
        assert_eq!(texts(Postgres, &format!("{atomic}; select 1")), [atomic, "select 1"]);
        let rule = "create rule r as on insert to t do also (insert into a values (1); insert into b values (2))";
        assert_eq!(texts(Postgres, &format!("{rule};select 1")), [rule, "select 1"]);
    }

    #[test]
    fn standard_strings_keep_backslashes() {
        assert_eq!(texts(Postgres, r"select '\'; select 2"), [r"select '\'", "select 2"]);
        assert_eq!(texts(Sqlite, r"select '\'; select 2"), [r"select '\'", "select 2"]);
        assert_eq!(texts(Mysql, r"select '\'; select 2'; select 3"), [r"select '\'; select 2'", "select 3"]);
    }

    #[test]
    fn sqlite_triggers_and_brackets() {
        let t = "create temp trigger x after insert on t begin update t set a = case when 1 then 2 else 3 end; delete from u; end";
        assert_eq!(texts(Sqlite, &format!("{t}; select [a;b] from t")), [t, "select [a;b] from t"]);
        assert_eq!(texts(Sqlite, "begin; select 1; end;"), ["begin", "select 1", "end"]);
    }

    #[test]
    fn mysql_routines_and_delimiters() {
        let p = "create procedure p(n int) begin declare i int default 0; if (n > 1) then set i = if(n>2, 1, 0); end if; \
                 while (i < n) do set i = i + 1; end while; case n when 1 then select 1; end case; l: loop leave l; end loop; end";
        assert_eq!(texts(Mysql, &format!("{p}; select 1")), [p, "select 1"]);
        assert_eq!(
            texts(Mysql, "delimiter //\ncreate procedure p() begin select 1; end //\ndelimiter ;\nselect 2;"),
            ["create procedure p() begin select 1; end", "select 2"]
        );
        assert_eq!(texts(Mysql, "select 5--3; # c ;\nselect 1 -- x;\n"), ["select 5--3", "select 1"]);
        assert_eq!(texts(Mysql, "/*!40101 SET NAMES utf8 */; /* plain */;"), ["/*!40101 SET NAMES utf8 */"]);
        assert_eq!(texts(Mariadb, "begin not atomic select 1; select 2; end; select 3").len(), 2);
    }

    #[test]
    fn offsets_count_utf16() {
        let s = split(Postgres, "select '😀';\nselect 2");
        assert_eq!((s[0].start, s[0].end), (0, 12));
        assert_eq!((s[1].start, s[1].end), (13, 21));
    }

    #[test]
    fn classes_and_warnings() {
        let one = |e, s: &str| split(e, s).remove(0);
        assert_eq!(one(Postgres, "with x as (delete from t returning *) select * from x").class, Class::Write);
        assert_eq!(one(Postgres, "with x as (select 1) select * from x for update").class, Class::Read);
        assert_eq!(one(Postgres, "select * into n from t").class, Class::Write);
        assert_eq!(one(Postgres, "explain (analyze, buffers) delete from t").class, Class::Write);
        assert_eq!(one(Postgres, "explain delete from t").class, Class::Read);
        assert_eq!(one(Postgres, "delete from t where id in (select 1)").warnings.len(), 0);
        // The WHERE of a subquery does not limit the outer statement.
        assert_eq!(one(Postgres, "update t set a = (select 1 where true)").warnings.len(), 1);
        assert_eq!(one(Postgres, "create unique index i on t(a)").verb, "CREATE INDEX");
        assert_eq!(one(Mysql, "drop table t").warnings.len(), 2);
        assert_eq!(one(Sqlite, "pragma table_info(t)").class, Class::Read);
        assert!(blocked_when_read_only(&one(Postgres, "begin read write")));
        assert!(blocked_when_read_only(&one(Postgres, "set default_transaction_read_only = off")));
        assert!(!blocked_when_read_only(&one(Postgres, "begin")));
    }

    #[test]
    fn parameters() {
        let s = &split(Postgres, "select :a, x::text, arr[1:n], ':no', $1, :a from t where j ? 'k'")[0];
        assert_eq!(s.params, [":a", "$1"]);
        let v = |v: &str, bare| ParamValue { value: Some(v.into()), bare };
        let m = HashMap::from([(":a".into(), v("o'x\\", false)), ("$1".into(), v("-5", true))]);
        assert_eq!(bind_params(Postgres, "select :a, 1-$1, ':a'", &m).unwrap(), "select E'o''x\\\\', 1- -5, ':a'");
        assert!(bind_params(Postgres, "select $1", &HashMap::from([("$1".into(), v("1; drop table t", true))])).is_err());
        assert!(bind_params(Postgres, "select :b", &m).is_err());
        let m = HashMap::from([("?1".into(), v("a", false)), ("?2".into(), ParamValue { value: None, bare: false })]);
        assert_eq!(bind_params(Sqlite, "select ?, ?", &m).unwrap(), "select 'a', NULL");
    }

    #[test]
    fn filter_expressions_cannot_escape() {
        assert!(check_expression(Postgres, "a > 1 and (b = ';' or c is null)").is_ok());
        for bad in ["1=1; drop table t", "1=1) or (1=1", "a = 'x", "(a", "a /* b"] {
            assert!(check_expression(Postgres, bad).is_err(), "{bad}");
        }
    }
}
