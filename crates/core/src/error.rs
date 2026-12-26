use serde::Serialize;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// The request itself is wrong.
    Invalid,
    /// The database refused a statement.
    Database,
    Permission,
    Auth,
    Tls,
    Network,
    /// The connection ended while it was in use.
    ConnectionLost,
    Timeout,
    Cancelled,
    /// The file or row is locked by someone else.
    Locked,
    /// All connections of the pool or the server are in use.
    Exhausted,
    Unsupported,
    ReadOnly,
    /// A row changed or disappeared since it was loaded.
    Conflict,
    NotFound,
    /// A password or key passphrase is needed. `data` says which.
    NeedsSecret,
    /// An SSH host key has to be confirmed. `data` describes it.
    HostKey,
    Credentials,
    Io,
    Internal,
}

/// Every failure that reaches the interface.
#[derive(Debug, Clone, Serialize, thiserror::Error)]
#[error("{message}")]
#[serde(rename_all = "camelCase")]
pub struct Error {
    pub kind: Kind,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// SQLSTATE or the engine's own error number
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Character offset into the statement, counted from 0
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl Error {
    pub fn new(kind: Kind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into(), detail: None, hint: None, code: None, position: None, data: None }
    }
    pub fn invalid(m: impl Into<String>) -> Self {
        Self::new(Kind::Invalid, m)
    }
    pub fn unsupported(m: impl Into<String>) -> Self {
        Self::new(Kind::Unsupported, m)
    }
    pub fn internal(m: impl std::fmt::Display) -> Self {
        Self::new(Kind::Internal, m.to_string())
    }
    pub fn cancelled() -> Self {
        Self::new(Kind::Cancelled, "Cancelled")
    }
    pub fn read_only() -> Self {
        Self::new(Kind::ReadOnly, "This connection profile is read-only, so BakuDB does not send changes through it.")
    }
    pub fn hint(mut self, h: impl Into<String>) -> Self {
        self.hint = Some(h.into());
        self
    }
    pub fn detail(mut self, d: impl Into<String>) -> Self {
        self.detail = Some(d.into());
        self
    }
    pub fn data(mut self, d: serde_json::Value) -> Self {
        self.data = Some(d);
        self
    }
    /// Puts what was being done in front of the message.
    pub fn context(mut self, c: impl std::fmt::Display) -> Self {
        self.message = format!("{c}: {}", self.message);
        self
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::new(Kind::Io, e.to_string())
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::invalid(format!("Invalid JSON: {e}"))
    }
}
impl From<tokio::task::JoinError> for Error {
    fn from(e: tokio::task::JoinError) -> Self {
        Self::internal(e)
    }
}
