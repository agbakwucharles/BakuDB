// Mirrors of the Rust types that cross the IPC border (crates/core/src/*.rs, src-tauri/src/*.rs).

export type Engine = "postgres" | "sqlite" | "mysql" | "mariadb" | "redis" | "mongodb";
export type ErrorKind =
  | "invalid" | "database" | "permission" | "auth" | "tls" | "network" | "connectionLost" | "timeout" | "cancelled" | "locked" | "exhausted"
  | "unsupported" | "readOnly" | "conflict" | "notFound" | "needsSecret" | "hostKey" | "credentials" | "io" | "internal";
export interface AppError {
  kind: ErrorKind;
  message: string;
  detail?: string;
  hint?: string;
  code?: string;
  position?: number;
  data?: unknown;
}

export type TlsMode = "verify" | "verifyCa" | "require" | "prefer" | "disable";
export interface TlsConfig {
  mode: TlsMode;
  caFile: string | null;
  certFile: string | null;
  keyFile: string | null;
}
export interface SshConfig {
  host: string;
  port: number;
  username: string;
  auth: "agent" | "key" | "password";
  keyFile: string | null;
}
export interface Profile {
  id: string;
  name: string;
  engine: Engine;
  host: string;
  port: number;
  socket: string | null;
  database: string;
  username: string;
  file: string;
  tls: TlsConfig;
  ssh: SshConfig | null;
  readOnly: boolean;
  connectTimeoutSecs: number;
  queryTimeoutSecs: number;
  maxConnections: number;
  options: string;
  groupId: string | null;
  favorite: boolean;
  environment: string;
  notes: string;
}
export interface SavedProfile {
  profile: Profile;
  hasPassword: boolean;
  hasSshSecret: boolean;
  lastUsedAt: number | null;
}
export interface Group {
  id: string;
  name: string;
}
export interface Favorite {
  profileId: string;
  database: string;
  schema: string;
  kind: string;
  name: string;
}

export type ObjectKind = "table" | "view" | "materializedView" | "sequence" | "function" | "procedure" | "trigger" | "type" | "extension" | "index" | "event";
export interface Capabilities {
  sql: boolean;
  databases: boolean;
  schemas: boolean;
  objectKinds: ObjectKind[];
  editData: boolean;
  transactions: boolean;
  transactionalDdl: boolean;
  savepoints: boolean;
  isolationLevels: string[];
  explain: boolean;
  explainAnalyze: boolean;
  monitoring: boolean;
  sessions: boolean;
  slowQueries: boolean;
  roles: boolean;
  manageRoles: boolean;
  createSchema: boolean;
  alterColumn: boolean;
  alterConstraints: boolean;
  comments: boolean;
  backup: boolean;
}
export interface SqlInfo {
  kind: "sql";
  engine: Engine;
  version: string;
  user: string | null;
  database: string | null;
  defaultSchema: string | null;
  encrypted: boolean | null;
  readOnly: boolean;
  superuser: boolean | null;
  notes: string[];
  capabilities: Capabilities;
}
export interface RedisInfo {
  kind: "redis";
  version: string;
  mode: string;
  role: string;
  databases: number | null;
  keyspace: [number, number][];
  encrypted: boolean;
  notes: string[];
}
export interface MongoDbInfo {
  name: string;
  sizeBytes: number | null;
}
export interface MongoInfo {
  kind: "mongodb";
  version: string;
  topology: string;
  encrypted: boolean;
  databases: MongoDbInfo[];
  notes: string[];
}
export type Info = SqlInfo | RedisInfo | MongoInfo;

export type Category = "text" | "number" | "bool" | "date" | "json" | "binary" | "array" | "uuid" | "enum" | "other";
export interface Column {
  name: string;
  typeName: string;
  category: Category;
}
/** Text, a shortened text (`t`, of `n` bytes), or the first bytes of binary data as hexadecimal digits */
export type Cell = string | null | { t: string; n: number } | { b: string; n: number };
export type Row = Cell[];

export interface RunOutput {
  columns: Column[];
  rows: Row[];
  truncated: boolean;
  affected: number | null;
  notices: { severity: string; message: string }[];
}
export type StatementClass = "read" | "write" | "ddl" | "transaction" | "session" | "other";
export interface StatementResult {
  index: number;
  text: string;
  start: number;
  end: number;
  verb: string;
  class: StatementClass;
  durationMs: number;
  output: RunOutput | null;
  error: AppError | null;
}
export interface TxInfo {
  state: "none" | "active" | "failed";
  since: number | null;
}
export interface ScriptResult {
  results: StatementResult[];
  tx: TxInfo;
  newSession: boolean;
  skipped: number;
}
export interface Statement {
  text: string;
  start: number;
  end: number;
  verb: string;
  class: StatementClass;
  params: string[];
  warnings: string[];
  incomplete: boolean;
  terminated: boolean;
}

export interface SchemaInfo {
  name: string;
  system: boolean;
  owner: string | null;
}
export interface ObjectInfo {
  kind: ObjectKind;
  schema: string;
  name: string;
  id: string | null;
  detail: string | null;
}
export interface ColumnDef {
  name: string;
  typeName: string;
  category: Category | null;
  nullable: boolean;
  default: string | null;
  identity: string | null;
  generated: string | null;
  comment: string | null;
  enumValues: string[] | null;
}
export interface KeyDef {
  name: string | null;
  columns: string[];
}
export interface FkDef {
  name: string | null;
  columns: string[];
  refSchema: string;
  refTable: string;
  refColumns: string[];
  onUpdate: string | null;
  onDelete: string | null;
}
export interface CheckDef {
  name: string | null;
  expression: string;
}
export interface IndexDef {
  name: string;
  unique: boolean;
  constraint: boolean;
  method: string | null;
  columns: string[];
  definition: string;
  sizeBytes: number | null;
  scans: number | null;
}
export interface NamedDef {
  name: string;
  definition: string;
}
export interface TableDetail {
  schema: string;
  name: string;
  kind: string;
  comment: string | null;
  owner: string | null;
  columns: ColumnDef[];
  primaryKey: KeyDef | null;
  foreignKeys: FkDef[];
  uniques: KeyDef[];
  checks: CheckDef[];
  otherConstraints: NamedDef[];
  indexes: IndexDef[];
  triggers: NamedDef[];
  definition: string | null;
  estimatedRows: number | null;
  sizeBytes: number | null;
  rowKey: { kind: "primaryKey" | "unique" | "rowid" | null; columns: string[] };
  notEditable: string | null;
  extension: string | null;
}

export interface PlanNode {
  title: string;
  target: string | null;
  joinType: string | null;
  details: [string, string][];
  startupCost: number | null;
  totalCost: number | null;
  estimatedRows: number | null;
  actualRows: number | null;
  loops: number | null;
  actualMs: number | null;
  sharedHit: number | null;
  sharedRead: number | null;
  children: PlanNode[];
}
export interface Plan {
  measured: boolean;
  planningMs: number | null;
  executionMs: number | null;
  root: PlanNode | null;
  raw: string;
  notes: string[];
}
export interface Metric {
  key: string;
  label: string;
  value: number | null;
  unit: "count" | "bytes" | "ms" | "percent" | "total" | "seconds";
  unavailable: string | null;
}
export interface Grid {
  columns: Column[];
  rows: Row[];
  note: string | null;
}

export type Edit = { t: "null" } | { t: "default" } | { t: "text"; v: string } | { t: "hex"; v: string };
export type Values = Record<string, Edit>;
export type RowChange = { kind: "insert"; values: Values } | { kind: "update"; key: Values; values: Values; original: Values } | { kind: "delete"; key: Values; original: Values };
export interface Filter {
  column: string;
  op: string;
  value: string;
}
export interface Sort {
  column: string;
  desc: boolean;
}
export interface Browse {
  schema: string;
  table: string;
  columns: string[];
  filters: Filter[];
  any: boolean;
  condition: string;
  sort: Sort[];
  limit: number;
  offset: number;
}
export interface Page {
  columns: Column[];
  rows: Row[];
  keys: Row[];
  hasMore: boolean;
  sql: string;
}
export interface Applied {
  inserted: number;
  updated: number;
  deleted: number;
}

export interface TableSpec {
  schema: string;
  name: string;
  comment: string | null;
  columns: ColumnDef[];
  primaryKey: KeyDef | null;
  uniques: KeyDef[];
  checks: CheckDef[];
  foreignKeys: FkDef[];
}
interface On {
  schema: string;
  table: string;
}
export type Change =
  | { op: "createSchema"; name: string }
  | { op: "dropSchema"; name: string; cascade: boolean }
  | { op: "createTable"; table: TableSpec }
  | ({ op: "renameTable"; to: string } & On)
  | { op: "dropObject"; kind: ObjectKind; schema: string; name: string; cascade: boolean; table?: string | null; arguments?: string | null }
  | ({ op: "truncateTable"; cascade: boolean } & On)
  | ({ op: "addColumn"; column: ColumnDef } & On)
  | ({ op: "alterColumn"; from: ColumnDef; to: ColumnDef; using?: string | null } & On)
  | ({ op: "dropColumn"; column: string; cascade: boolean } & On)
  | ({ op: "addPrimaryKey"; key: KeyDef } & On)
  | ({ op: "addUnique"; key: KeyDef } & On)
  | ({ op: "addCheck"; check: CheckDef } & On)
  | ({ op: "addForeignKey"; key: FkDef } & On)
  | ({ op: "dropConstraint"; name: string; kind: "primaryKey" | "unique" | "check" | "foreignKey" } & On)
  | ({ op: "createIndex"; name: string; unique: boolean; method: string | null; columns: string[]; filter: string | null; concurrently: boolean } & On)
  | { op: "createView"; schema: string; name: string; query: string; materialized: boolean; replace: boolean }
  | { op: "refreshView"; schema: string; name: string }
  | ({ op: "comment"; column: ColumnDef | null; text: string | null } & On);
export interface DdlPlan {
  statements: string[];
  warnings: string[];
  transactional: boolean;
  destructive: boolean;
}
export interface DdlDone {
  ran: number;
  error: AppError | null;
  failed: string | null;
  rolledBack: boolean;
  partial: boolean;
}

export interface Role {
  name: string;
  login: boolean;
  superuser: boolean;
  createDb: boolean;
  createRole: boolean;
  inherit: boolean;
  replication: boolean;
  bypassRls: boolean;
  connectionLimit: number;
  validUntil: string | null;
  memberOf: string[];
  comment: string | null;
  system: boolean;
}
export interface Privilege {
  kind: "schema" | "table";
  schema: string;
  object: string;
  privilege: string;
  grantable: boolean;
  grantor: string;
}
export interface RoleAttributes {
  login?: boolean;
  superuser?: boolean;
  createDb?: boolean;
  createRole?: boolean;
  inherit?: boolean;
  replication?: boolean;
  connectionLimit?: number;
  validUntil?: string;
}
export type RoleChange =
  | { op: "create" | "alter"; name: string; attributes: RoleAttributes }
  | { op: "drop"; name: string }
  | { op: "join" | "leave"; role: string; member: string }
  | { op: "grant"; role: string; schema: string; object: string; privileges: string[]; grantable: boolean }
  | { op: "revoke"; role: string; schema: string; object: string; privileges: string[] };

export type FileFormat = "csv" | "json" | "jsonl" | "sql" | "xlsx";
export interface ExportOptions {
  format: FileFormat;
  delimiter: string;
  header: boolean;
  nullText: string;
  table: string;
  encoding: string;
}
export interface Exported {
  rows: number;
  bytes: number;
  notes: string[];
}
export interface ImportSource {
  path: string;
  format: FileFormat;
  delimiter: string;
  header: boolean;
  encoding: string;
  nullText: string;
  sheet: string;
}
export interface ImportPreview {
  columns: string[];
  rows: (string | null)[][];
  sheets: string[];
}
export interface Mapping {
  source: number;
  column: string;
}
export interface Imported {
  inserted: number;
  skipped: number;
  errors: [number, string][];
  stopped: AppError | null;
  partial: boolean;
}
export interface ScriptReport {
  statements: number;
  failed: number;
  errors: [string, AppError][];
  partial: boolean;
}

export type Content = "full" | "schemaOnly" | "dataOnly";
export interface Tool {
  name: string;
  path: string;
  version: string;
  major: number;
  mariadb: boolean;
}
export interface BackupDone {
  bytes: number;
  tool: string;
  notes: string[];
}
export interface Restored {
  statements: number | null;
  errors: string[];
  partial: boolean;
  notes: string[];
}
export interface Inspection {
  format: string;
  engine: Engine | null;
  bytes: number;
  about: string[];
  entries: string[];
  more: boolean;
}
export interface BackupItem {
  id: number;
  profileId: string | null;
  profileName: string;
  database: string;
  kind: "backup" | "restore";
  format: string;
  content: Content;
  path: string;
  bytes: number | null;
  tool: string | null;
  startedAt: number;
  durationMs: number;
  status: "done" | "failed" | "cancelled" | "partial";
  message: string | null;
  exists: boolean;
}

export interface Difference {
  object: string;
  table: string | null;
  name: string;
  state: "missing" | "additional" | "changed";
  source: string | null;
  target: string | null;
}
export interface Step {
  summary: string;
  sql: string[];
  warnings: string[];
  destructive: boolean;
}
export interface Migration {
  differences: Difference[];
  steps: Step[];
  before: string[];
  after: string[];
  transactional: boolean;
  notes: string[];
  script: string;
}
export type CodeTarget = "prisma" | "typescript" | "python" | "sqlalchemy" | "sql" | "queries";
export interface Code {
  text: string;
  language: string;
  extension: string;
  notes: string[];
}

export interface SavedQuery {
  id: string;
  name: string;
  folder: string;
  engine: Engine | null;
  profileId: string | null;
  sql: string;
  updatedAt: number;
}
export interface HistoryItem {
  id: number;
  profileId: string | null;
  database: string;
  sql: string;
  ranAt: number;
  durationMs: number;
  rows: number | null;
  affected: number | null;
  error: string | null;
}

export interface Settings {
  theme: "system" | "dark" | "light";
  editorTheme: "auto" | "dark" | "light" | "contrast";
  editorFontSize: number;
  editorTabSize: number;
  editorWordWrap: boolean;
  editorMinimap: boolean;
  autocomplete: boolean;
  keywordCase: "upper" | "lower" | "preserve";
  rowLimit: number;
  pageSize: number;
  autocommit: boolean;
  stopOnError: boolean;
  dateFormat: "iso" | "local";
  longTransactionSecs: number;
  restoreTabs: boolean;
  historyEnabled: boolean;
  historyDays: number;
  historyMax: number;
  monitorIntervalSecs: number;
  monitorHistory: boolean;
  monitorHistoryDays: number;
  postgresTools: string;
  mysqlTools: string;
  shortcuts: Record<string, string>;
  logLevel: "error" | "warn" | "info" | "debug";
}
export interface AppInfo {
  version: string;
  os: string;
  dataDir: string;
}

/** Text, or hexadecimal digits for what is not UTF-8 */
export interface Bin {
  v: string;
  hex: boolean;
}
export interface RedisKey {
  key: Bin;
  kind: string;
  ttlMs: number | null;
}
export interface RedisValue {
  key: Bin;
  kind: string;
  ttlMs: number | null;
  length: number;
  encoding: string | null;
  memory: number | null;
  text: Bin | null;
  entries: { name: Bin | null; value: Bin }[];
  next: string | null;
}
export type RedisChange =
  | { op: "setString"; value: Bin; create: boolean }
  | { op: "hashSet"; field: Bin; value: Bin; create: boolean }
  | { op: "hashDelete"; field: Bin }
  | { op: "listPush"; value: Bin; front: boolean; create: boolean }
  | { op: "listSet"; index: number; expected: Bin; value: Bin }
  | { op: "listDelete"; index: number; expected: Bin }
  | { op: "setAdd"; member: Bin; create: boolean }
  | { op: "setDelete" | "sortedDelete"; member: Bin }
  | { op: "sortedAdd"; member: Bin; score: string; create: boolean }
  | { op: "streamAdd"; fields: [Bin, Bin][]; create: boolean }
  | { op: "streamDelete"; id: string }
  | { op: "expire"; ttlMs: number | null }
  | { op: "rename"; to: Bin }
  | { op: "delete" };
export interface CommandCheck {
  writes: boolean;
  warning: string | null;
  refused: string | null;
}
export interface CollectionInfo {
  name: string;
  kind: string;
}
export interface Docs {
  docs: string[];
  hasMore: boolean;
  durationMs: number;
}
export interface Find {
  filter: string;
  projection: string;
  sort: string;
  skip: number;
  limit: number;
}
