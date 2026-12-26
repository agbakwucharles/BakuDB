import type { Category, Cell, Engine, ObjectKind } from "./types";

export const isMysql = (e: Engine) => e === "mysql" || e === "mariadb";

/** Words that need quotes as a name in at least one of the engines */
const RESERVED = new Set(
  "all analyse analyze and any array as asc asymmetric authorization between both by case cast check collate column constraint create cross current_date current_time current_timestamp current_user database default delete desc distinct div do else end except exists false fetch for foreign from full grant group groups having if in index initially inner insert intersect interval into is join key keys kill left like limit localtime lock match natural not null offset on only or order outer over partition primary range rank read references release rename repeat replace returning right row rows schema select session_user set show some symmetric system table then to trailing trigger true union unique update usage use user using values variadic when where while window with write".split(" "),
);
export function quote(e: Engine, name: string) {
  const q = isMysql(e) ? "`" : '"';
  return q + name.replaceAll(q, q + q) + q;
}
/** Quotes only where it is needed, for text the user reads and edits. */
export function ident(e: Engine, name: string) {
  const plain = e === "postgres" ? /^[a-z_][a-z0-9_]*$/ : /^[A-Za-z_][A-Za-z0-9_]*$/;
  return plain.test(name) && !RESERVED.has(name.toLowerCase()) ? name : quote(e, name);
}
export function qualified(e: Engine, schema: string, name: string) {
  return schema && !(e === "sqlite" && schema === "main") ? `${ident(e, schema)}.${ident(e, name)}` : ident(e, name);
}
export function literal(e: Engine, c: Cell, category: Category) {
  if (c === null) return "NULL";
  if (typeof c === "object" && "b" in c) return e === "postgres" ? `'\\x${c.b}'` : `X'${c.b}'`;
  const s = typeof c === "string" ? c : c.t;
  if (category === "number" && /^-?\d+(\.\d+)?([eE][+-]?\d+)?$/.test(s)) return s;
  return `'${(isMysql(e) ? s.replaceAll("\\", "\\\\") : s).replaceAll("'", "''")}'`;
}

export const dialect = (e: Engine | undefined) => (e === "postgres" ? "pgsql" : e && isMysql(e) ? "mysql" : "sql");

export const KINDS: Record<ObjectKind, { one: string; many: string }> = {
  table: { one: "Table", many: "Tables" },
  view: { one: "View", many: "Views" },
  materializedView: { one: "Materialized view", many: "Materialized views" },
  sequence: { one: "Sequence", many: "Sequences" },
  function: { one: "Function", many: "Functions" },
  procedure: { one: "Procedure", many: "Procedures" },
  trigger: { one: "Trigger", many: "Triggers" },
  type: { one: "Type", many: "Types" },
  extension: { one: "Extension", many: "Extensions" },
  index: { one: "Index", many: "Indexes" },
  event: { one: "Event", many: "Events" },
};
export const hasRows = (k: string) => k === "table" || k === "view" || k === "materializedView";
