//! Runs SQL files of any size, statement by statement. Dumps from `pg_dump` may contain COPY data.

use crate::{
    adapter::Session,
    error::{Error, Kind, Result},
    job::Job,
    model::*,
    pg::PgSession,
    sql::{self, Statement},
};
use encoding_rs_io::DecodeReaderBytesBuilder;
use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, BufReader},
    path::Path,
};

const MAX_STATEMENT: usize = 64 * 1024 * 1024;

pub enum Piece {
    Statement(Statement),
    /// The rows that follow a `COPY … FROM stdin`
    Copy {
        statement: String,
        data: Vec<u8>,
        last: bool,
    },
}

/// Reads one statement at a time.
pub struct Reader<R> {
    engine: Engine,
    lines: BufReader<R>,
    pub bytes: u64,
    delimiter: String,
    ready: std::collections::VecDeque<Statement>,
    copy: Option<String>,
}

impl<R: std::io::Read> Reader<R> {
    pub fn new(engine: Engine, r: R) -> Self {
        Self { engine, lines: BufReader::with_capacity(1 << 16, r), bytes: 0, delimiter: ";".into(), ready: Default::default(), copy: None }
    }

    fn line(&mut self, buf: &mut String) -> Result<usize> {
        let mut raw = Vec::new();
        let n = self.lines.read_until(b'\n', &mut raw)?;
        self.bytes += n as u64;
        buf.push_str(std::str::from_utf8(&raw).map_err(|_| Error::invalid("The file is not valid UTF-8 text. Choose its encoding."))?);
        Ok(n)
    }

    pub fn read(&mut self) -> Result<Option<Piece>> {
        if let Some(statement) = self.copy.clone() {
            let mut data = String::new();
            let mut last = false;
            while data.len() < 256 * 1024 && !last {
                let from = data.len();
                if self.line(&mut data)? == 0 {
                    return Err(Error::invalid("The file ends in the middle of COPY data."));
                }
                if data[from..].trim_end() == "\\." {
                    data.truncate(from);
                    last = true;
                }
            }
            if last {
                self.copy = None;
            }
            return Ok(Some(Piece::Copy { statement, data: data.into_bytes(), last }));
        }
        if let Some(s) = self.ready.pop_front() {
            return Ok(Some(Piece::Statement(s)));
        }
        let mut text = String::new();
        loop {
            let from = text.len();
            let end = self.line(&mut text)? == 0;
            let line = text[from..].trim();
            if text[..from].trim().is_empty() {
                if line.starts_with("--") {
                    text.clear();
                    if end { return Ok(None) } else { continue }
                }
                // Commands of psql. Nothing else that starts with a backslash is accepted, because psql could run programs.
                if self.engine == Engine::Postgres && line.starts_with('\\') {
                    let word = line.split_whitespace().next().unwrap_or("");
                    if matches!(word, "\\restrict" | "\\unrestrict") {
                        text.clear();
                        continue;
                    }
                    return Err(Error::unsupported(format!("The file contains the psql command {word}, which BakuDB does not run.")));
                }
                if self.engine.is_mysql() && line.get(..10).is_some_and(|l| l.eq_ignore_ascii_case("delimiter ")) {
                    self.delimiter = line[10..].trim().to_string();
                    text.clear();
                    continue;
                }
            }
            if text.len() > MAX_STATEMENT {
                return Err(Error::invalid("One statement of this file is larger than 64 MB."));
            }
            if !end && !line.ends_with(&self.delimiter) && !(self.delimiter == ";" && line.contains(';')) {
                continue;
            }
            let prefix = if self.delimiter == ";" { String::new() } else { format!("DELIMITER {}\n", self.delimiter) };
            let list = sql::split(self.engine, &format!("{prefix}{text}"));
            if end || list.last().is_none_or(|l| l.terminated && !l.incomplete) {
                if let Some(l) = list.last().filter(|l| l.verb == "COPY" && self.engine == Engine::Postgres) {
                    let up = l.text.to_uppercase();
                    if up.trim_end().ends_with("FROM STDIN") || up.contains("FROM STDIN ") {
                        self.copy = Some(l.text.clone());
                    }
                }
                self.ready = list.into();
                if self.copy.is_some() {
                    self.ready.pop_back();
                }
                return match self.ready.pop_front() {
                    Some(s) => Ok(Some(Piece::Statement(s))),
                    None if self.copy.is_some() => self.read(),
                    None if end => Ok(None),
                    None => {
                        text.clear();
                        continue;
                    }
                };
            }
        }
    }
}

pub fn open_text(path: &Path, encoding: &str) -> Result<impl std::io::Read + Send + use<>> {
    let label = if encoding.is_empty() { "utf-8" } else { encoding };
    let enc =
        encoding_rs::Encoding::for_label(label.as_bytes()).ok_or_else(|| Error::invalid(format!("“{label}” is not a known encoding.")))?;
    let file = std::fs::File::open(path).map_err(|e| Error::new(Kind::Io, format!("{}: {e}", path.display())))?;
    // UTF-8 is passed through and checked later, so broken text is noticed instead of replaced.
    let mut b = DecodeReaderBytesBuilder::new();
    if enc == encoding_rs::UTF_8 {
        b.utf8_passthru(true).strip_bom(true).bom_override(true)
    } else {
        b.encoding(Some(enc))
    };
    Ok(b.build(file))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptOptions {
    pub encoding: String,
    /// Everything or nothing. MySQL commits schema statements anyway.
    pub single_transaction: bool,
    pub stop_on_error: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptReport {
    pub statements: u64,
    pub failed: u64,
    /// The first errors, with the statement they belong to
    pub errors: Vec<(String, Error)>,
    /// Some statements took effect although others failed.
    pub partial: bool,
}

pub async fn run_file(job: &Job, engine: Engine, s: &mut dyn Session, path: &Path, o: &ScriptOptions) -> Result<ScriptReport> {
    let total = std::fs::metadata(path)?.len();
    let mut reader = Reader::new(engine, open_text(path, &o.encoding)?);
    let mut report = ScriptReport::default();
    if o.single_transaction {
        s.exec("BEGIN", &[]).await?;
    }
    let result = async {
        loop {
            job.check()?;
            // Parsing a chunk takes far less time than sending it.
            let Some(piece) = tokio::task::block_in_place(|| reader.read())? else { break };
            let cancel = s.canceller();
            let (text, done) = match piece {
                Piece::Statement(st) => {
                    if o.single_transaction && st.class == sql::Class::Transaction && !st.verb.contains("SAVEPOINT") {
                        return Err(Error::invalid(format!("The file contains {}, so it cannot run as one transaction.", st.verb)));
                    }
                    let r = job.guard(cancel, async { s.run(&st.text, 1).await.map(drop) }).await;
                    (st.text, r)
                }
                Piece::Copy { statement, data, last } => {
                    let r = job.guard(cancel, copy(s, &statement, data, last, &mut reader)).await;
                    (statement, r)
                }
            };
            match done {
                Ok(()) => report.statements += 1,
                Err(e) if e.kind == Kind::Cancelled || e.kind == Kind::ConnectionLost => return Err(e),
                Err(e) => {
                    report.failed += 1;
                    if report.errors.len() < 100 {
                        report.errors.push((text.chars().take(500).collect(), e));
                    }
                    if o.stop_on_error || o.single_transaction {
                        break;
                    }
                }
            }
            job.report(reader.bytes.min(total), Some(total), &format!("{} statements", report.statements));
        }
        Ok(())
    }
    .await;
    if o.single_transaction {
        let end = if result.is_ok() && report.failed == 0 { "COMMIT" } else { "ROLLBACK" };
        let ended = s.exec(end, &[]).await;
        result?;
        ended?;
    } else {
        result?;
        report.partial = report.failed > 0 && report.statements > 0;
    }
    if o.single_transaction && report.failed > 0 {
        report.statements = 0;
    }
    Ok(report)
}

async fn copy<R: std::io::Read>(
    s: &mut dyn Session,
    statement: &str,
    first: Vec<u8>,
    mut last: bool,
    reader: &mut Reader<R>,
) -> Result<()> {
    let pg = s.as_postgres().ok_or_else(|| Error::unsupported("Only PostgreSQL loads COPY data."))?;
    let mut sink = pg.copy_in(statement).await?;
    let mut data = first;
    loop {
        PgSession::copy_send(&mut sink, data).await?;
        if last {
            return PgSession::copy_end(sink).await;
        }
        match tokio::task::block_in_place(|| reader.read())? {
            Some(Piece::Copy { data: d, last: l, .. }) => (data, last) = (d, l),
            _ => return Err(Error::internal("COPY data ended early")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(e: Engine, s: &str) -> Vec<String> {
        let mut r = Reader::new(e, s.as_bytes());
        let mut out = Vec::new();
        while let Some(p) = r.read().unwrap() {
            out.push(match p {
                Piece::Statement(s) => s.text,
                Piece::Copy { data, last, .. } => format!("{}|{last}", String::from_utf8(data).unwrap()),
            });
        }
        out
    }

    #[test]
    fn reads_dumps() {
        let dump = "-- head\n\\restrict abc\nSET x = 1;\nCREATE FUNCTION f() AS $$\nbegin;\nend; $$;\nCOPY t (a) FROM stdin;\n1;\n\\N\n\\.\n\nSELECT 1; SELECT\n 2;\nselect 3";
        assert_eq!(
            read(Engine::Postgres, dump),
            ["SET x = 1", "CREATE FUNCTION f() AS $$\nbegin;\nend; $$", "1;\n\\N\n|true", "SELECT 1", "SELECT\n 2", "select 3"]
        );
        assert_eq!(
            read(Engine::Mysql, "select 1;\nDELIMITER ;;\ncreate procedure p() begin\nselect 1;\nend ;;\nDELIMITER ;\nselect 2;\n"),
            ["select 1", "create procedure p() begin\nselect 1;\nend", "select 2"]
        );
    }

    #[test]
    fn refuses_programs() {
        assert!(Reader::new(Engine::Postgres, "\\! rm -rf /\n".as_bytes()).read().is_err());
    }
}
