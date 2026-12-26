use crate::{
    adapter::*,
    config::expand_home,
    error::{Error, Kind, Result},
    model::*,
};
use async_trait::async_trait;
use rusqlite::{Connection, InterruptHandle, OpenFlags, limits::Limit, types::ValueRef};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::sync::oneshot;

const MAX_RESULT_BYTES: usize = 64 * 1024 * 1024;

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

/// The connection stays on one thread, because statements block it.
pub struct SqliteSession {
    jobs: std::sync::mpsc::Sender<Job>,
    interrupt: Arc<Interrupt>,
}

struct Interrupt(InterruptHandle);
#[async_trait]
impl Cancel for Interrupt {
    async fn cancel(&self) -> Result<()> {
        self.0.interrupt();
        Ok(())
    }
}

pub fn error(e: rusqlite::Error) -> Error {
    use rusqlite::ErrorCode::*;
    let mut out =
        match &e {
            rusqlite::Error::SqliteFailure(f, message) => {
                let kind = match f.code {
                    DatabaseBusy | DatabaseLocked => Kind::Locked,
                    ReadOnly => Kind::ReadOnly,
                    OperationInterrupted => Kind::Cancelled,
                    PermissionDenied | AuthorizationForStatementDenied => Kind::Permission,
                    CannotOpen => Kind::Io,
                    _ => Kind::Database,
                };
                let mut out = Error::new(kind, message.clone().unwrap_or_else(|| f.to_string()));
                out.code = Some(f.extended_code.to_string());
                match f.code {
                    DatabaseBusy | DatabaseLocked => out.hint = Some(
                        "Another program, or another tab with an open transaction, is using this database. Try again when it is finished."
                            .into(),
                    ),
                    NotADatabase => out.hint = Some("The file is not an SQLite database, or it is encrypted.".into()),
                    _ => {}
                }
                out
            }
            rusqlite::Error::SqlInputError { msg, .. } => Error::new(Kind::Database, msg.clone()),
            other => Error::new(Kind::Database, other.to_string()),
        };
    if let rusqlite::Error::SqlInputError { offset, error, sql, .. } = &e {
        out.position = usize::try_from(*offset).ok().and_then(|o| sql.get(..o)).map(|s| s.chars().count());
        out.code = Some(error.extended_code.to_string());
    }
    out
}

/// Opens an existing file. `create` allows a new one.
pub fn open_plain(path: &Path, read_only: bool, create: bool) -> Result<Connection> {
    if !create && !path.is_file() {
        return Err(Error::new(Kind::NotFound, format!("{} does not exist.", path.display())));
    }
    let mut flags = OpenFlags::SQLITE_OPEN_NO_MUTEX;
    flags |= if read_only { OpenFlags::SQLITE_OPEN_READ_ONLY } else { OpenFlags::SQLITE_OPEN_READ_WRITE };
    if create {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let c = Connection::open_with_flags(path, flags).map_err(error)?;
    // The file is opened lazily, so this is where a wrong file is noticed.
    c.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)).map_err(error)?;
    Ok(c)
}

fn cell(v: ValueRef<'_>) -> Cell {
    match v {
        ValueRef::Null => Cell::Null,
        ValueRef::Integer(i) => Cell::Text(i.to_string()),
        // `{:?}` is the shortest text that reads back as the same number.
        ValueRef::Real(f) => Cell::Text(format!("{f:?}")),
        ValueRef::Text(t) => Cell::Text(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => Cell::Bytes(b.to_vec()),
    }
}

pub fn category_of(declared: &str) -> Category {
    let t = declared.to_uppercase();
    let has = |list: &[&str]| list.iter().any(|x| t.contains(x));
    if has(&["BOOL"]) {
        Category::Bool
    } else if has(&["INT", "REAL", "FLOA", "DOUB", "NUMERIC", "DECIMAL"]) {
        Category::Number
    } else if has(&["DATE", "TIME"]) {
        Category::Date
    } else if has(&["JSON"]) {
        Category::Json
    } else if has(&["BLOB"]) {
        Category::Binary
    } else if has(&["CHAR", "CLOB", "TEXT"]) {
        Category::Text
    } else {
        Category::Other
    }
}

fn columns(st: &rusqlite::Statement<'_>) -> Vec<Column> {
    st.columns()
        .map(|c| {
            let t = c.decl_type().unwrap_or("").to_string();
            Column { name: c.name().into(), category: category_of(&t), type_name: t }
        })
        .collect()
}

fn bind(st: &mut rusqlite::Statement<'_>, params: &[Param]) -> Result<()> {
    if st.parameter_count() != params.len() {
        return Err(Error::invalid("This statement has parameters without a value."));
    }
    for (n, p) in params.iter().enumerate() {
        match p {
            Param::Null => st.raw_bind_parameter(n + 1, rusqlite::types::Null),
            Param::Text(s) => st.raw_bind_parameter(n + 1, s),
            Param::Bytes(b) => st.raw_bind_parameter(n + 1, b),
        }
        .map_err(error)?;
    }
    Ok(())
}

impl SqliteSession {
    pub async fn connect(t: &Target) -> Result<Self> {
        let (path, ro) = (expand_home(&t.profile.file), t.profile.read_only);
        let (jobs, queue) = std::sync::mpsc::channel::<Job>();
        let (ready, opened) = oneshot::channel();
        std::thread::Builder::new().name("sqlite".into()).spawn(move || {
            let open = || -> Result<Connection> {
                let c = open_plain(&path, ro, false)?;
                c.busy_timeout(Duration::from_secs(5)).map_err(error)?;
                c.execute_batch("PRAGMA foreign_keys = ON").map_err(error)?;
                // Files can come from anywhere, so functions in their schema get no extra trust.
                c.execute_batch("PRAGMA trusted_schema = OFF").map_err(error)?;
                if ro {
                    // The file is opened for reading only. This makes it visible, and covers attached files.
                    c.execute_batch("PRAGMA query_only = ON").map_err(error)?;
                }
                c.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 10).map_err(error)?;
                Ok(c)
            };
            match open() {
                Err(e) => drop(ready.send(Err(e))),
                Ok(mut c) => {
                    if ready.send(Ok(c.get_interrupt_handle())).is_err() {
                        return;
                    }
                    while let Ok(job) = queue.recv() {
                        job(&mut c);
                    }
                }
            }
        })?;
        let handle = opened.await.map_err(Error::internal)??;
        Ok(Self { jobs, interrupt: Arc::new(Interrupt(handle)) })
    }

    async fn on_thread<R: Send + 'static>(&self, f: impl FnOnce(&mut Connection) -> Result<R> + Send + 'static) -> Result<R> {
        let (tx, rx) = oneshot::channel();
        let gone = || Error::new(Kind::ConnectionLost, "The database connection has ended.");
        self.jobs.send(Box::new(move |c| drop(tx.send(f(c))))).map_err(|_| gone())?;
        rx.await.map_err(|_| gone())?
    }
}

#[async_trait]
impl Session for SqliteSession {
    fn canceller(&self) -> Arc<dyn Cancel> {
        self.interrupt.clone()
    }
    fn is_closed(&self) -> bool {
        false
    }

    async fn run(&mut self, sql: &str, limit: usize) -> Result<RunOutput> {
        let sql = sql.to_string();
        self.on_thread(move |c| {
            let mut st = c.prepare(&sql).map_err(error)?;
            bind(&mut st, &[])?;
            let mut out = RunOutput { columns: columns(&st), ..Default::default() };
            let count = st.column_count();
            let read_only = st.readonly();
            let before = c.total_changes();
            let mut bytes = 0;
            let mut rows = st.raw_query();
            // A statement that writes runs to its end. A query stops after the wanted rows.
            while let Some(r) = rows.next().map_err(error)? {
                if out.rows.len() >= limit || bytes > MAX_RESULT_BYTES {
                    out.truncated = true;
                    if read_only {
                        break;
                    }
                    continue;
                }
                let row: Row = (0..count).map(|n| r.get_ref(n).map(cell)).collect::<Result<_, _>>().map_err(error)?;
                bytes += row.iter().map(Cell::size).sum::<usize>();
                out.rows.push(row);
            }
            drop(rows);
            if !read_only {
                // DDL leaves the counter of the statement before, so the total is compared.
                out.affected = Some(if c.total_changes() > before { c.changes() } else { 0 });
            }
            Ok(out)
        })
        .await
    }

    async fn fetch(&mut self, sql: &str, params: &[Param]) -> Result<Vec<Row>> {
        let (sql, params) = (sql.to_string(), params.to_vec());
        self.on_thread(move |c| {
            let mut st = c.prepare(&sql).map_err(error)?;
            bind(&mut st, &params)?;
            let count = st.column_count();
            let mut rows = st.raw_query();
            let mut out = Vec::new();
            while let Some(r) = rows.next().map_err(error)? {
                out.push((0..count).map(|n| r.get_ref(n).map(cell)).collect::<Result<Row, _>>().map_err(error)?);
            }
            Ok(out)
        })
        .await
    }

    async fn exec(&mut self, sql: &str, params: &[Param]) -> Result<u64> {
        let (sql, params) = (sql.to_string(), params.to_vec());
        self.on_thread(move |c| {
            let mut st = c.prepare(&sql).map_err(error)?;
            bind(&mut st, &params)?;
            let before = c.total_changes();
            let mut rows = st.raw_query();
            while rows.next().map_err(error)?.is_some() {}
            drop(rows);
            Ok(if c.total_changes() > before { c.changes() } else { 0 })
        })
        .await
    }

    async fn stream(&mut self, sql: &str, params: &[Param], out: ChunkSender) -> Result<()> {
        let (sql, params) = (sql.to_string(), params.to_vec());
        self.on_thread(move |c| {
            let mut st = c.prepare(&sql).map_err(error)?;
            if !st.readonly() {
                return Err(Error::invalid("Only a query can be exported."));
            }
            bind(&mut st, &params)?;
            let count = st.column_count();
            if out.blocking_send(Chunk::Columns(columns(&st))).is_err() {
                return Ok(());
            }
            let mut rows = st.raw_query();
            let mut chunk = Vec::with_capacity(500);
            while let Some(r) = rows.next().map_err(error)? {
                chunk.push((0..count).map(|n| r.get_ref(n).map(cell)).collect::<Result<Row, _>>().map_err(error)?);
                if chunk.len() == 500 && out.blocking_send(Chunk::Rows(std::mem::take(&mut chunk))).is_err() {
                    return Ok(());
                }
            }
            let _ = out.blocking_send(Chunk::Rows(chunk));
            Ok(())
        })
        .await
    }

    async fn tx_state(&mut self) -> Result<TxState> {
        self.on_thread(|c| Ok(if c.is_autocommit() { TxState::None } else { TxState::Active })).await
    }
}
