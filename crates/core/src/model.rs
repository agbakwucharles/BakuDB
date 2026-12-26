//! Types shared by all adapters and the interface.

use serde::{Deserialize, Serialize, Serializer, ser::SerializeMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Postgres,
    Sqlite,
    Mysql,
    Mariadb,
    Redis,
    Mongodb,
}

impl Engine {
    pub fn label(self) -> &'static str {
        match self {
            Self::Postgres => "PostgreSQL",
            Self::Sqlite => "SQLite",
            Self::Mysql => "MySQL",
            Self::Mariadb => "MariaDB",
            Self::Redis => "Redis",
            Self::Mongodb => "MongoDB",
        }
    }
    pub fn is_mysql(self) -> bool {
        matches!(self, Self::Mysql | Self::Mariadb)
    }
    pub fn is_sql(self) -> bool {
        !matches!(self, Self::Redis | Self::Mongodb)
    }
    pub fn default_port(self) -> u16 {
        match self {
            Self::Postgres => 5432,
            Self::Sqlite => 0,
            Self::Mysql | Self::Mariadb => 3306,
            Self::Redis => 6379,
            Self::Mongodb => 27017,
        }
    }
}

/// What the connected engine can do. The interface shows only what is listed here.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub sql: bool,
    /// Each database needs its own connection, and contains schemas.
    pub databases: bool,
    pub schemas: bool,
    pub object_kinds: Vec<ObjectKind>,
    pub edit_data: bool,
    pub transactions: bool,
    pub transactional_ddl: bool,
    pub savepoints: bool,
    pub isolation_levels: Vec<&'static str>,
    pub explain: bool,
    pub explain_analyze: bool,
    pub monitoring: bool,
    pub sessions: bool,
    pub slow_queries: bool,
    pub roles: bool,
    pub manage_roles: bool,
    pub create_schema: bool,
    pub alter_column: bool,
    pub alter_constraints: bool,
    pub comments: bool,
    pub backup: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ObjectKind {
    Table,
    View,
    MaterializedView,
    Sequence,
    Function,
    Procedure,
    Trigger,
    Type,
    Extension,
    Index,
    Event,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub engine: Engine,
    pub version: String,
    pub user: Option<String>,
    pub database: Option<String>,
    pub default_schema: Option<String>,
    pub encrypted: Option<bool>,
    /// The server itself enforces read-only for this session.
    pub read_only: bool,
    pub superuser: Option<bool>,
    /// Restrictions that were detected, such as a connection pooler
    pub notes: Vec<String>,
    pub capabilities: Capabilities,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Category {
    Text,
    Number,
    Bool,
    Date,
    Json,
    Binary,
    Array,
    Uuid,
    Enum,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Column {
    pub name: String,
    pub type_name: String,
    pub category: Category,
}

/// Longest text sent to a grid cell. The rest is loaded when the value is opened.
pub const MAX_CELL: usize = 20_000;
/// Longest binary preview
pub const MAX_BIN: usize = 1024;

/// Values travel as text exactly as the server wrote them, so numbers never lose precision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell {
    Null,
    Text(String),
    Bytes(Vec<u8>),
}

impl Cell {
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s),
            _ => None,
        }
    }
    pub fn into_text(self) -> Option<String> {
        match self {
            Self::Text(s) => Some(s),
            _ => None,
        }
    }
    pub fn size(&self) -> usize {
        match self {
            Self::Null => 0,
            Self::Text(s) => s.len(),
            Self::Bytes(b) => b.len(),
        }
    }
    /// The whole value, for the value inspector.
    pub fn full(&self) -> serde_json::Value {
        match self {
            Self::Null => serde_json::Value::Null,
            Self::Text(s) => s.clone().into(),
            Self::Bytes(b) => serde_json::json!({ "b": hex(b), "n": b.len() }),
        }
    }
}

impl Serialize for Cell {
    /// `null`, `"text"`, `{t: shortened text, n: bytes}` or `{b: hex of the first bytes, n: bytes}`
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Null => s.serialize_none(),
            Self::Text(t) if t.len() <= MAX_CELL => s.serialize_str(t),
            Self::Text(t) => {
                let mut m = s.serialize_map(Some(2))?;
                m.serialize_entry("t", &t[..t.floor_char_boundary(MAX_CELL)])?;
                m.serialize_entry("n", &t.len())?;
                m.end()
            }
            Self::Bytes(b) => {
                let mut m = s.serialize_map(Some(2))?;
                m.serialize_entry("b", &hex(&b[..b.len().min(MAX_BIN)]))?;
                m.serialize_entry("n", &b.len())?;
                m.end()
            }
        }
    }
}

pub type Row = Vec<Cell>;

pub fn hex(b: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    b.iter().flat_map(|x| [D[(x >> 4) as usize] as char, D[(x & 15) as usize] as char]).collect()
}
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.as_bytes();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    s.chunks(2).map(|p| Some(((p[0] as char).to_digit(16)? * 16 + (p[1] as char).to_digit(16)?) as u8)).collect()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub severity: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunOutput {
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    /// More rows existed than were kept.
    pub truncated: bool,
    pub affected: Option<u64>,
    pub notices: Vec<Notice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TxState {
    /// Each statement commits on its own.
    None,
    Active,
    /// A statement failed, and only a rollback is accepted.
    Failed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaInfo {
    pub name: String,
    pub system: bool,
    pub owner: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectInfo {
    pub kind: ObjectKind,
    pub schema: String,
    pub name: String,
    /// Tells overloaded functions apart.
    pub id: Option<String>,
    /// Arguments, owner table or version, depending on the kind
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ColumnDef {
    pub name: String,
    pub type_name: String,
    #[serde(skip_deserializing)]
    pub category: Option<Category>,
    pub nullable: bool,
    /// SQL expression
    pub default: Option<String>,
    /// `always`, `by default` or `auto_increment`
    pub identity: Option<String>,
    pub generated: Option<String>,
    pub comment: Option<String>,
    pub enum_values: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct KeyDef {
    pub name: Option<String>,
    pub columns: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FkDef {
    pub name: Option<String>,
    pub columns: Vec<String>,
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    pub on_update: Option<String>,
    pub on_delete: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CheckDef {
    pub name: Option<String>,
    /// The expression without `CHECK (…)`
    pub expression: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IndexDef {
    pub name: String,
    pub unique: bool,
    /// Created by a primary key or unique constraint, so it cannot be dropped on its own
    pub constraint: bool,
    pub method: Option<String>,
    pub columns: Vec<String>,
    pub definition: String,
    pub size_bytes: Option<i64>,
    /// Number of scans the server counted
    pub scans: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NamedDef {
    pub name: String,
    pub definition: String,
}

/// How rows of a table are told apart when they are edited.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RowKey {
    /// `primaryKey`, `unique` or `rowid`. Empty when rows cannot be identified.
    pub kind: Option<&'static str>,
    pub columns: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableDetail {
    pub schema: String,
    pub name: String,
    /// `table`, `view`, `materializedView`, `foreignTable`, `partitionedTable` or `virtualTable`
    pub kind: String,
    pub comment: Option<String>,
    pub owner: Option<String>,
    pub columns: Vec<ColumnDef>,
    pub primary_key: Option<KeyDef>,
    pub foreign_keys: Vec<FkDef>,
    pub uniques: Vec<KeyDef>,
    pub checks: Vec<CheckDef>,
    /// Constraints without a structured form here, such as exclusion constraints
    pub other_constraints: Vec<NamedDef>,
    pub indexes: Vec<IndexDef>,
    pub triggers: Vec<NamedDef>,
    /// The query of a view, or the statement SQLite and MySQL stored
    pub definition: Option<String>,
    /// From statistics, never counted
    pub estimated_rows: Option<i64>,
    pub size_bytes: Option<i64>,
    pub row_key: RowKey,
    /// Set when rows of this relation cannot be edited
    pub not_editable: Option<String>,
    /// The PostgreSQL extension that made it. It is managed with the extension, not on its own.
    pub extension: Option<String>,
}

impl TableDetail {
    pub fn is_table(&self) -> bool {
        matches!(self.kind.as_str(), "table" | "partitionedTable")
    }
    /// A primary key, else a unique constraint whose columns are all required.
    pub fn pick_row_key(&mut self) {
        let required = |k: &KeyDef| k.columns.iter().all(|c| self.columns.iter().any(|d| &d.name == c && !d.nullable));
        if self.row_key.kind.is_none() {
            if let Some(pk) = &self.primary_key {
                self.row_key = RowKey { kind: Some("primaryKey"), columns: pk.columns.clone() };
            } else if let Some(u) = self.uniques.iter().find(|u| required(u)) {
                self.row_key = RowKey { kind: Some("unique"), columns: u.columns.clone() };
            }
        }
        if self.not_editable.is_none() {
            self.not_editable = if !self.is_table() {
                Some("Rows can be edited in tables only.".into())
            } else if self.row_key.kind.is_none() {
                Some(
                    "This table has no primary key and no unique constraint on required columns, so a row cannot be identified safely."
                        .into(),
                )
            } else {
                None
            };
        }
    }
}

/// A step of an execution plan. Values the server did not report are missing, not zero.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanNode {
    pub title: String,
    pub target: Option<String>,
    pub join_type: Option<String>,
    pub details: Vec<(String, String)>,
    pub startup_cost: Option<f64>,
    pub total_cost: Option<f64>,
    pub estimated_rows: Option<f64>,
    /// Per loop
    pub actual_rows: Option<f64>,
    pub loops: Option<f64>,
    /// Milliseconds, per loop and including children
    pub actual_ms: Option<f64>,
    pub shared_hit: Option<f64>,
    pub shared_read: Option<f64>,
    pub children: Vec<PlanNode>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// The query ran and the numbers were measured.
    pub measured: bool,
    pub planning_ms: Option<f64>,
    pub execution_ms: Option<f64>,
    pub root: Option<PlanNode>,
    /// What the server returned
    pub raw: String,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Metric {
    pub key: &'static str,
    pub label: &'static str,
    pub value: Option<f64>,
    /// `count`, `bytes`, `ms`, `percent`, `total` (a counter that only grows) or `seconds`
    pub unit: &'static str,
    /// Why there is no value
    pub unavailable: Option<String>,
}

impl Metric {
    pub fn new(key: &'static str, label: &'static str, unit: &'static str, value: Option<f64>) -> Self {
        let unavailable = value.is_none().then(|| "The server did not report this value.".to_string());
        Self { key, label, value, unit, unavailable }
    }
    pub fn missing(key: &'static str, label: &'static str, unit: &'static str, why: impl Into<String>) -> Self {
        Self { key, label, value: None, unit, unavailable: Some(why.into()) }
    }
}

/// A list with free columns, for administration views that differ between engines.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Grid {
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    pub note: Option<String>,
}
