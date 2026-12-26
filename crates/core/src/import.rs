//! Reads files and inserts their rows with bound values.

use crate::{
    adapter::*,
    error::{Error, Kind, Result},
    export::{FileFormat, delimiter},
    job::Job,
    model::*,
    script::open_text,
    sql::{dialect::list, qualified},
};
use calamine::{Data, Reader as _};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{collections::BTreeSet, path::Path};
use tokio::sync::mpsc;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub path: String,
    pub format: FileFormat,
    pub delimiter: String,
    pub header: bool,
    pub encoding: String,
    /// Text that means a missing value in CSV files
    pub null_text: String,
    /// Sheet of a spreadsheet. Empty means the first.
    #[serde(default)]
    pub sheet: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub sheets: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mapping {
    /// Position in the file
    pub source: usize,
    pub column: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOptions {
    pub mapping: Vec<Mapping>,
    pub batch: usize,
    /// One transaction for the whole file. Otherwise each batch is saved on its own.
    pub all_or_nothing: bool,
    /// Leave out rows the database refuses, instead of stopping.
    pub skip_errors: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Imported {
    pub inserted: u64,
    pub skipped: u64,
    /// Row of the file, counted from 1 without the header, and why it was refused
    pub errors: Vec<(u64, String)>,
    /// Why the import ended early
    pub stopped: Option<Error>,
    /// Rows were saved although the import did not finish.
    pub partial: bool,
}

type Record = Vec<Option<String>>;

/// One JSON object. Numbers stay as they are written, so long ones are not rounded.
struct Fields(Vec<(String, Option<String>)>);

fn json_text(raw: &RawValue) -> Option<String> {
    match raw.get() {
        "null" => None,
        t if t.starts_with('"') => serde_json::from_str(t).ok(),
        t => Some(t.to_string()),
    }
}

impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Fields;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> Result<Fields, A::Error> {
                let mut out = Vec::new();
                while let Some((k, v)) = m.next_entry::<String, Box<RawValue>>()? {
                    out.push((k, json_text(&v)));
                }
                Ok(Fields(out))
            }
        }
        d.deserialize_map(V)
    }
}

/// Visits the objects of a list one by one, without loading the file.
struct EachRow<'a>(&'a mut dyn FnMut(Fields) -> bool);
impl<'de> serde::de::Visitor<'de> for EachRow<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a list of objects")
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while let Some(v) = seq.next_element::<Fields>()? {
            if !(self.0)(v) {
                return Err(serde::de::Error::custom("stopped"));
            }
        }
        Ok(())
    }
}

fn json_rows(src: &Source, each: &mut dyn FnMut(Fields) -> bool) -> Result<()> {
    let r = std::io::BufReader::new(open_text(Path::new(&src.path), &src.encoding)?);
    let mut stopped = false;
    let mut f = |v| {
        stopped = !each(v);
        !stopped
    };
    let result = if src.format == FileFormat::Jsonl {
        let mut lines = serde_json::Deserializer::from_reader(r).into_iter::<Fields>();
        loop {
            match lines.next() {
                Some(Ok(v)) => {
                    if !f(v) {
                        break Ok(());
                    }
                }
                Some(Err(e)) => break Err(e),
                None => break Ok(()),
            }
        }
    } else {
        serde::Deserializer::deserialize_seq(&mut serde_json::Deserializer::from_reader(r), EachRow(&mut f))
    };
    if stopped {
        Ok(())
    } else {
        result.map_err(|e: serde_json::Error| {
            Error::invalid(format!("The JSON file could not be read. It has to contain a list of objects. {e}"))
        })
    }
}

fn sheet_text(d: &Data) -> Option<String> {
    match d {
        Data::Empty => None,
        Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => Some(format!("{f:.0}")),
        Data::DateTime(t) => {
            let (y, m, d, h, mi, s, ms) = t.to_ymd_hms_milli();
            let date = format!("{y:04}-{m:02}-{d:02}");
            Some(if h == 0 && mi == 0 && s == 0 && ms == 0 {
                date
            } else {
                format!("{date} {h:02}:{mi:02}:{s:02}.{ms:03}").trim_end_matches(".000").into()
            })
        }
        Data::Bool(b) => Some(b.to_string()),
        other => Some(other.to_string()),
    }
}

/// Calls `each` for every row until it returns false. Returns the column names and the sheets.
fn read(src: &Source, each: &mut dyn FnMut(Record) -> bool) -> Result<(Vec<String>, Vec<String>)> {
    let path = Path::new(&src.path);
    let numbered = |n: usize| (1..=n).map(|i| format!("Column {i}")).collect::<Vec<_>>();
    match src.format {
        FileFormat::Csv => {
            let mut r = csv::ReaderBuilder::new()
                .delimiter(delimiter(&src.delimiter)?)
                .has_headers(false)
                .flexible(true)
                .from_reader(open_text(path, &src.encoding)?);
            let mut names: Option<Vec<String>> = None;
            for (n, rec) in r.records().enumerate() {
                let rec = rec.map_err(|e| match e.kind() {
                    csv::ErrorKind::Utf8 { .. } => {
                        Error::invalid(format!("Line {} is not valid UTF-8 text. Choose the encoding of the file.", n + 1))
                    }
                    _ => Error::invalid(format!("The file could not be read: {e}")),
                })?;
                if names.is_none() {
                    names = Some(if src.header { rec.iter().map(Into::into).collect() } else { numbered(rec.len()) });
                    if src.header {
                        continue;
                    }
                }
                if !each(rec.iter().map(|c| (c != src.null_text).then(|| c.to_string())).collect()) {
                    break;
                }
            }
            Ok((names.unwrap_or_default(), vec![]))
        }
        FileFormat::Json | FileFormat::Jsonl => {
            // Objects may leave out fields, so the first rows decide which columns exist.
            let mut names: Vec<String> = Vec::new();
            let mut seen = BTreeSet::new();
            let mut n = 0;
            json_rows(src, &mut |o| {
                n += 1;
                for (k, _) in o.0 {
                    if seen.insert(k.clone()) {
                        names.push(k);
                    }
                }
                n < 1000
            })?;
            json_rows(src, &mut |mut o| each(names.iter().map(|k| o.0.iter_mut().find(|f| &f.0 == k).and_then(|f| f.1.take())).collect()))?;
            Ok((names, vec![]))
        }
        FileFormat::Xlsx => {
            // Spreadsheets are compressed, so a small file can grow a lot. They are read into memory as a whole.
            if std::fs::metadata(path)?.len() > 100 * 1024 * 1024 {
                return Err(Error::unsupported("Spreadsheets larger than 100 MB cannot be imported. Save the sheet as CSV."));
            }
            let mut book =
                calamine::open_workbook_auto(path).map_err(|e| Error::invalid(format!("The spreadsheet could not be read: {e}")))?;
            let sheets = book.sheet_names();
            let name = if src.sheet.is_empty() { sheets.first().cloned().unwrap_or_default() } else { src.sheet.clone() };
            let range = book.worksheet_range(&name).map_err(|e| Error::invalid(format!("The sheet “{name}” could not be read: {e}")))?;
            let mut rows = range.rows();
            let names = match src.header {
                true => rows.next().unwrap_or_default().iter().map(|c| sheet_text(c).unwrap_or_default()).collect(),
                false => numbered(range.width()),
            };
            for r in rows {
                if !each(r.iter().map(sheet_text).collect()) {
                    break;
                }
            }
            Ok((names, sheets))
        }
        FileFormat::Sql => Err(Error::invalid("SQL files are run, not mapped to a table.")),
    }
}

pub async fn preview(src: Source) -> Result<Preview> {
    tokio::task::spawn_blocking(move || {
        let mut rows = Vec::new();
        let (columns, sheets) = read(&src, &mut |r| {
            rows.push(r.into_iter().map(|c| c.map(|c| c.chars().take(500).collect())).collect());
            rows.len() < 50
        })?;
        Ok(Preview { columns, rows, sheets })
    })
    .await?
}

/// A quick check for the preview. The database has the last word.
pub fn problem(v: Option<&str>, c: &ColumnDef) -> Option<String> {
    let Some(v) = v else {
        return (!c.nullable && c.default.is_none() && c.identity.is_none()).then(|| format!("“{}” is required.", c.name));
    };
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let ok = match c.category {
        Some(Category::Number) => v.trim().parse::<f64>().is_ok(),
        Some(Category::Bool) => {
            matches!(v.trim().to_lowercase().as_str(), "true" | "false" | "t" | "f" | "yes" | "no" | "y" | "n" | "on" | "off" | "0" | "1")
        }
        Some(Category::Uuid) => v.bytes().filter(u8::is_ascii_hexdigit).count() == 32,
        Some(Category::Json) => serde_json::from_str::<serde::de::IgnoredAny>(v).is_ok(),
        Some(Category::Enum) => c.enum_values.as_ref().is_none_or(|e| e.iter().any(|x| x == v)),
        Some(Category::Date) if c.type_name == "date" => v.len() >= 8 && v.get(..4).is_some_and(digits),
        _ => true,
    };
    (!ok).then(|| format!("“{}” does not look like {}.", v.chars().take(40).collect::<String>(), c.type_name))
}

fn insert_sql(e: Engine, t: &TableDetail, cols: &[String], rows: usize) -> String {
    let mut n = 0;
    let one = |n: &mut usize| {
        let marks: Vec<String> = cols
            .iter()
            .map(|_| {
                *n += 1;
                match e {
                    Engine::Postgres => format!("${n}"),
                    _ => "?".into(),
                }
            })
            .collect();
        format!("({})", marks.join(", "))
    };
    let all: Vec<String> = (0..rows).map(|_| one(&mut n)).collect();
    format!("INSERT INTO {} ({}) VALUES {}", qualified(e, &t.schema, &t.name), list(e, cols), all.join(", "))
}

pub async fn run(job: &Job, e: Engine, s: &mut dyn Session, t: &TableDetail, src: Source, o: &ImportOptions) -> Result<Imported> {
    if !t.is_table() {
        return Err(Error::unsupported("Rows can be imported into tables only."));
    }
    if o.mapping.is_empty() {
        return Err(Error::invalid("Map at least one column."));
    }
    let mut cols: Vec<String> = Vec::new();
    for m in &o.mapping {
        let c = t
            .columns
            .iter()
            .find(|c| c.name == m.column)
            .ok_or_else(|| Error::invalid(format!("The table has no column “{}”.", m.column)))?;
        if c.generated.is_some() {
            return Err(Error::invalid(format!("“{}” is calculated by the database.", c.name)));
        }
        if cols.contains(&c.name) {
            return Err(Error::invalid(format!("“{}” is mapped twice.", c.name)));
        }
        cols.push(c.name.clone());
    }
    let binary: Vec<bool> = cols.iter().map(|n| t.columns.iter().any(|c| &c.name == n && c.category == Some(Category::Binary))).collect();
    // Servers accept between 32,766 and 65,535 parameters in one statement.
    let batch = o.batch.clamp(1, 5000).min(30_000 / cols.len()).max(1);
    let (tx, mut rx) = mpsc::channel::<Vec<Record>>(4);
    let sources: Vec<usize> = o.mapping.iter().map(|m| m.source).collect();
    let reader = tokio::task::spawn_blocking(move || {
        let mut chunk = Vec::with_capacity(batch);
        read(&src, &mut |mut r| {
            chunk.push(sources.iter().map(|&i| r.get_mut(i).and_then(Option::take)).collect());
            chunk.len() < batch || tx.blocking_send(std::mem::take(&mut chunk)).is_ok()
        })?;
        if !chunk.is_empty() {
            let _ = tx.blocking_send(chunk);
        }
        Ok::<_, Error>(())
    });

    let mut done = Imported::default();
    let mut row = 0u64;
    // Inserted and skipped rows as of the last commit
    let mut saved = (0, 0);
    let full = insert_sql(e, t, &cols, batch);
    if o.all_or_nothing {
        s.exec("BEGIN", &[]).await?;
    }
    let result: Result<()> = async {
        while let Some(rows) = rx.recv().await {
            job.check()?;
            let count = rows.len();
            let bound: Vec<Param> = rows
                .into_iter()
                .flat_map(|r| r.into_iter().zip(&binary))
                .map(|(v, bin)| match v {
                    None => Param::Null,
                    // Exports write binary values as hexadecimal digits.
                    Some(v) if *bin => unhex(v.trim_start_matches("\\x")).map_or(Param::Text(v), Param::Bytes),
                    Some(v) => Param::Text(v),
                })
                .collect();
            let sql = if count == batch { full.clone() } else { insert_sql(e, t, &cols, count) };
            if !o.all_or_nothing {
                s.exec("BEGIN", &[]).await?;
            }
            s.exec("SAVEPOINT bakudb_batch", &[]).await?;
            let cancel = s.canceller();
            match job.guard(cancel.clone(), s.exec(&sql, &bound)).await {
                Ok(_) => done.inserted += count as u64,
                Err(x) if matches!(x.kind, Kind::Cancelled | Kind::ConnectionLost) => return Err(x),
                Err(_) => {
                    // Row by row, to name the row that is wrong and to keep the others.
                    s.exec("ROLLBACK TO SAVEPOINT bakudb_batch", &[]).await?;
                    let single = insert_sql(e, t, &cols, 1);
                    for (n, r) in bound.chunks(cols.len()).enumerate() {
                        job.check()?;
                        s.exec("SAVEPOINT bakudb_row", &[]).await?;
                        match job.guard(cancel.clone(), s.exec(&single, r)).await {
                            Ok(_) => done.inserted += 1,
                            Err(x) if matches!(x.kind, Kind::Cancelled | Kind::ConnectionLost) => return Err(x),
                            Err(x) => {
                                s.exec("ROLLBACK TO SAVEPOINT bakudb_row", &[]).await?;
                                let number = row + n as u64 + 1;
                                if !o.skip_errors {
                                    return Err(x.context(format!("Row {number}")));
                                }
                                done.skipped += 1;
                                if done.errors.len() < 1000 {
                                    done.errors.push((number, x.message));
                                }
                            }
                        }
                    }
                }
            }
            if !o.all_or_nothing {
                s.exec("COMMIT", &[]).await?;
                saved = (done.inserted, done.skipped);
            }
            row += count as u64;
            job.report(row, None, "rows read");
        }
        Ok(())
    }
    .await;
    // Closing the channel ends the reader.
    drop(rx);
    let result = match (result, reader.await?) {
        (Ok(()), r) => r,
        (e, _) => e,
    };
    match result {
        Ok(()) => {
            if o.all_or_nothing {
                s.exec("COMMIT", &[]).await?;
            }
        }
        Err(x) => {
            let _ = s.exec("ROLLBACK", &[]).await;
            // Only complete batches were saved.
            (done.inserted, done.skipped) = saved;
            done.partial = done.inserted > 0;
            done.stopped = Some(x);
        }
    }
    Ok(done)
}
