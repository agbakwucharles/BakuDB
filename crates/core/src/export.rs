//! Writes rows to files as they arrive. The file appears under its name only when it is complete.

use crate::{
    adapter::*,
    error::{Error, Result},
    job::Job,
    model::*,
    sql::dialect::{cell_literal, list},
};
use rust_xlsxwriter::{Format, Workbook};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{
    io::{BufWriter, Write},
    path::Path,
};
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileFormat {
    Csv,
    Json,
    /// One JSON object per line
    Jsonl,
    Sql,
    Xlsx,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExportOptions {
    pub format: FileFormat,
    pub delimiter: String,
    pub header: bool,
    /// How a missing value is written in CSV
    pub null_text: String,
    /// Name of the target table, for SQL
    pub table: String,
    /// `utf-8`, `utf-8-bom`, or a legacy encoding
    pub encoding: String,
}
impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            format: FileFormat::Csv,
            delimiter: ",".into(),
            header: true,
            null_text: String::new(),
            table: "table_name".into(),
            encoding: "utf-8".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Exported {
    pub rows: u64,
    pub bytes: u64,
    pub notes: Vec<String>,
}

pub fn delimiter(s: &str) -> Result<u8> {
    match s {
        "\\t" | "\t" | "tab" => Ok(b'\t'),
        s if s.len() == 1 && s.is_ascii() && !matches!(s, "\"" | "\n" | "\r") => Ok(s.as_bytes()[0]),
        _ => Err(Error::invalid("The delimiter must be one plain character.")),
    }
}

/// A number JSON can hold without quotes. `NaN`, `007` and `1.` cannot.
fn json_number(s: &str) -> bool {
    let d = s.strip_prefix('-').unwrap_or(s);
    serde_json::from_str::<&RawValue>(s).is_ok() && d.starts_with(|c: char| c.is_ascii_digit())
}

pub fn json_value(c: &Cell, col: &Column) -> Result<Box<RawValue>> {
    let text = |s: &str| serde_json::value::to_raw_value(s).map_err(Error::from);
    let raw = |s: &str| RawValue::from_string(s.to_string()).map_err(Error::from);
    match c {
        Cell::Null => raw("null"),
        Cell::Bytes(b) => text(&hex(b)),
        // The digits are copied, so nothing is rounded here. The reader may still round.
        Cell::Text(s) if col.category == Category::Number && json_number(s) => raw(s),
        Cell::Text(s) if col.category == Category::Bool && matches!(s.as_str(), "true" | "1") => raw("true"),
        Cell::Text(s) if col.category == Category::Bool && matches!(s.as_str(), "false" | "0") => raw("false"),
        Cell::Text(s) if col.category == Category::Json => raw(s).or_else(|_| text(s)),
        Cell::Text(s) => text(s),
    }
}

fn json_object(row: &Row, cols: &[Column]) -> Result<String> {
    let mut s = String::from("{");
    for (n, (c, col)) in row.iter().zip(cols).enumerate() {
        if n > 0 {
            s.push(',');
        }
        s.push_str(&serde_json::to_string(&col.name)?);
        s.push(':');
        s.push_str(json_value(c, col)?.get());
    }
    s.push('}');
    Ok(s)
}

/// Encodes text on its way to the file.
struct Encoded<W: Write> {
    out: W,
    encoding: &'static encoding_rs::Encoding,
    lost: bool,
}
impl<W: Write> Write for Encoded<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.encoding == encoding_rs::UTF_8 {
            return self.out.write(buf);
        }
        let text = std::str::from_utf8(buf).map_err(std::io::Error::other)?;
        let (bytes, _, lost) = self.encoding.encode(text);
        self.lost |= lost;
        self.out.write_all(&bytes)?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

enum Writer {
    Csv(Box<csv::WriterBuilder>, Box<Encoded<BufWriter<std::fs::File>>>),
    Text(Box<Encoded<BufWriter<std::fs::File>>>),
    Xlsx(Box<Workbook>),
}

struct Sink {
    engine: Engine,
    o: ExportOptions,
    cols: Vec<Column>,
    w: Writer,
    rows: u64,
    sheet_row: u32,
    notes: Vec<String>,
}

const SHEET_ROWS: u32 = 1_048_576;

impl Sink {
    fn new(engine: Engine, o: &ExportOptions, file: std::fs::File) -> Result<Self> {
        let label = if o.encoding.is_empty() || o.encoding == "utf-8-bom" { "utf-8" } else { &o.encoding };
        let encoding = encoding_rs::Encoding::for_label(label.as_bytes())
            .ok_or_else(|| Error::invalid(format!("“{label}” is not a known encoding.")))?;
        // The library writes UTF-8 instead of these, without saying so.
        if encoding.output_encoding() != encoding {
            return Err(Error::unsupported(format!("Files cannot be written in {}. Choose UTF-8.", encoding.name())));
        }
        let mut text = Box::new(Encoded { out: BufWriter::with_capacity(1 << 17, file), encoding, lost: false });
        if o.encoding == "utf-8-bom" {
            text.out.write_all(b"\xEF\xBB\xBF")?;
        }
        let w = match o.format {
            FileFormat::Csv => {
                let mut b = csv::WriterBuilder::new();
                b.delimiter(delimiter(&o.delimiter)?).flexible(true);
                Writer::Csv(Box::new(b), text)
            }
            FileFormat::Xlsx => Writer::Xlsx(Box::new(Workbook::new())),
            _ => Writer::Text(text),
        };
        Ok(Self { engine, o: o.clone(), cols: vec![], w, rows: 0, sheet_row: 0, notes: vec![] })
    }

    fn columns(&mut self, cols: Vec<Column>) -> Result<()> {
        self.cols = cols;
        match &mut self.w {
            Writer::Csv(b, w) if self.o.header => csv_record(b, w, self.cols.iter().map(|c| c.name.as_str()))?,
            Writer::Text(w) if self.o.format == FileFormat::Json => w.write_all(b"[")?,
            Writer::Xlsx(_) => self.sheet()?,
            _ => {}
        }
        Ok(())
    }

    fn sheet(&mut self) -> Result<()> {
        let Writer::Xlsx(book) = &mut self.w else { return Ok(()) };
        let sheet = book.add_worksheet_with_constant_memory().map_err(xlsx)?;
        self.sheet_row = 0;
        if self.o.header {
            let bold = Format::new().set_bold();
            for (n, c) in self.cols.iter().enumerate() {
                sheet.write_with_format(0, n as u16, &c.name, &bold).map_err(xlsx)?;
            }
            self.sheet_row = 1;
        }
        Ok(())
    }

    fn note(&mut self, n: &str) {
        if !self.notes.iter().any(|x| x == n) {
            self.notes.push(n.into());
        }
    }

    fn chunk(&mut self, rows: Vec<Row>) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        match self.o.format {
            FileFormat::Csv => {
                let Writer::Csv(b, w) = &mut self.w else { unreachable!() };
                for r in &rows {
                    let cells: Vec<String> = r
                        .iter()
                        .map(|c| match c {
                            Cell::Null => self.o.null_text.clone(),
                            Cell::Text(s) => s.clone(),
                            Cell::Bytes(b) => hex(b),
                        })
                        .collect();
                    csv_record(b, w, cells.iter().map(String::as_str))?;
                }
            }
            FileFormat::Json | FileFormat::Jsonl => {
                let lines = self.o.format == FileFormat::Jsonl;
                let Writer::Text(w) = &mut self.w else { unreachable!() };
                for (n, r) in rows.iter().enumerate() {
                    let o = json_object(r, &self.cols)?;
                    if lines {
                        writeln!(w, "{o}")?;
                    } else {
                        write!(w, "{}\n  {o}", if self.rows == 0 && n == 0 { "" } else { "," })?;
                    }
                }
            }
            FileFormat::Sql => {
                let names: Vec<String> = self.cols.iter().map(|c| c.name.clone()).collect();
                let names = list(self.engine, &names);
                let Writer::Text(w) = &mut self.w else { unreachable!() };
                for part in rows.chunks(100) {
                    writeln!(w, "INSERT INTO {} ({names}) VALUES", self.o.table)?;
                    for (n, r) in part.iter().enumerate() {
                        let vals: Vec<String> = r.iter().map(|c| cell_literal(self.engine, c)).collect();
                        writeln!(w, "  ({}){}", vals.join(", "), if n + 1 == part.len() { ";" } else { "," })?;
                    }
                }
            }
            FileFormat::Xlsx => {
                for r in &rows {
                    if self.sheet_row == SHEET_ROWS {
                        self.sheet()?;
                        self.note("The rows did not fit on one sheet, so the file has several.");
                    }
                    let (mut long, mut exact) = (false, false);
                    let Writer::Xlsx(book) = &mut self.w else { unreachable!() };
                    let last = book.worksheets().len() - 1;
                    let sheet = book.worksheet_from_index(last).map_err(xlsx)?;
                    for (n, c) in r.iter().enumerate() {
                        let col = n as u16;
                        let text = match c {
                            Cell::Null => continue,
                            Cell::Bytes(b) => hex(b),
                            Cell::Text(s) => s.clone(),
                        };
                        if self.cols[n].category == Category::Number && json_number(&text) {
                            // Spreadsheets keep about 15 digits, so longer numbers are stored as text.
                            if text.chars().filter(char::is_ascii_digit).count() <= 15 {
                                sheet.write_number(self.sheet_row, col, text.parse::<f64>().unwrap_or(0.0)).map_err(xlsx)?;
                                continue;
                            }
                            exact = true;
                        }
                        if text.chars().count() > 32_767 {
                            long = true;
                            sheet.write_string(self.sheet_row, col, text.chars().take(32_767).collect::<String>()).map_err(xlsx)?;
                        } else {
                            sheet.write_string(self.sheet_row, col, &text).map_err(xlsx)?;
                        }
                    }
                    self.sheet_row += 1;
                    if long {
                        self.note("Some values were longer than a spreadsheet cell allows and were cut to 32,767 characters.");
                    }
                    if exact {
                        self.note("Numbers with more than 15 digits were written as text, so that they stay exact.");
                    }
                }
            }
        }
        self.rows += rows.len() as u64;
        Ok(())
    }

    fn finish(mut self, path: &Path) -> Result<(u64, Vec<String>)> {
        match self.w {
            Writer::Csv(_, mut w) | Writer::Text(mut w) => {
                if self.o.format == FileFormat::Json {
                    w.write_all(if self.rows == 0 { b"]\n" } else { b"\n]\n" })?;
                }
                w.flush()?;
                if w.lost {
                    self.notes.push(format!("Some characters do not exist in {} and were replaced.", w.encoding.name()));
                }
                w.out.get_ref().sync_all()?;
            }
            Writer::Xlsx(mut book) => book.save(path).map_err(xlsx)?,
        }
        Ok((self.rows, self.notes))
    }
}

fn csv_record<'a>(b: &csv::WriterBuilder, w: &mut impl Write, cells: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut line = b.from_writer(Vec::new());
    line.write_record(cells).map_err(Error::internal)?;
    w.write_all(&line.into_inner().map_err(Error::internal)?)?;
    Ok(())
}
fn xlsx(e: rust_xlsxwriter::XlsxError) -> Error {
    Error::new(crate::error::Kind::Io, format!("The spreadsheet could not be written: {e}"))
}

/// A complete file that does not have its final name yet
struct Written {
    file: tempfile::NamedTempFile,
    done: Exported,
}
impl Written {
    fn keep(self, path: &Path) -> Result<Exported> {
        // Temporary files are private. The finished one gets the usual permissions of a new file.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(self.file.path(), std::fs::Permissions::from_mode(0o644))?;
        }
        self.file.persist(path).map_err(|e| Error::from(e.error))?;
        Ok(self.done)
    }
}

async fn write(job: &Job, engine: Engine, o: &ExportOptions, path: &Path, mut rx: mpsc::Receiver<Chunk>) -> Result<Written> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let file = tempfile::Builder::new().prefix(".bakudb-").tempfile_in(dir)?;
    let (o, job) = (o.clone(), job.clone());
    tokio::task::spawn_blocking(move || {
        let mut sink = Sink::new(engine, &o, file.reopen()?)?;
        while let Some(c) = rx.blocking_recv() {
            job.check()?;
            match c {
                Chunk::Columns(c) => sink.columns(c)?,
                Chunk::Rows(r) => sink.chunk(r)?,
            }
            job.report(sink.rows, None, "rows written");
        }
        job.check()?;
        let (rows, notes) = sink.finish(file.path())?;
        let bytes = std::fs::metadata(file.path())?.len();
        Ok(Written { file, done: Exported { rows, bytes, notes } })
    })
    .await?
}

/// Runs a query and writes all of its rows.
pub async fn query(
    job: &Job,
    engine: Engine,
    s: &mut dyn Session,
    sql: &str,
    params: &[Param],
    o: &ExportOptions,
    path: &Path,
) -> Result<Exported> {
    let (tx, rx) = mpsc::channel(4);
    let cancel = s.canceller();
    let read = job.guard(cancel, s.stream(sql, params, tx));
    let (read, written) = tokio::join!(read, write(job, engine, o, path, rx));
    // A query that failed half way must neither look complete nor replace an older file.
    match (read, written) {
        (Ok(()), w) => w?.keep(path),
        // The query ends early when the disk is full. The disk is the reason then.
        (Err(_), Err(w)) => Err(w),
        (Err(r), Ok(_)) => Err(r),
    }
}

/// Rows that are already loaded
pub async fn rows(engine: Engine, columns: Vec<Column>, rows: Vec<Row>, o: &ExportOptions, path: &Path) -> Result<Exported> {
    let (tx, rx) = mpsc::channel(2);
    let _ = tx.send(Chunk::Columns(columns)).await;
    let _ = tx.send(Chunk::Rows(rows)).await;
    drop(tx);
    write(&Job::quiet(), engine, o, path, rx).await?.keep(path)
}
