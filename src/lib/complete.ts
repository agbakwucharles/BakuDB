// Finds out what could follow the cursor. Only names are guessed here. What runs is decided by the backend's parser.
import { ident } from "./sql";
import type { Engine, TableDetail } from "./types";

export interface Suggestion {
  label: string;
  insert: string;
  kind: "column" | "table" | "view" | "schema" | "keyword" | "function" | "join" | "cte";
  detail?: string;
  doc?: string;
  /** Lower comes first */
  rank: number;
}

export interface Reference {
  schema: string;
  table: string;
  alias: string;
}

interface Token {
  text: string;
  /** Name with its quotes removed, or the text in upper case for comparing keywords */
  name: string;
  quoted: boolean;
  start: number;
  end: number;
}

/** Words, quoted names and punctuation. Strings and comments are left out. */
export function tokens(sql: string): Token[] {
  const out: Token[] = [];
  const re = /--[^\n]*|\/\*[\s\S]*?(?:\*\/|$)|(\$\w*\$)[\s\S]*?(?:\1|$)|'(?:[^']|'')*(?:'|$)|"((?:[^"]|"")*)(?:"|$)|`((?:[^`]|``)*)(?:`|$)|[\p{L}_][\p{L}\p{N}_$]*|\d[\w.]*|[^\s]/gu;
  for (const m of sql.matchAll(re)) {
    const t = m[0];
    if (t.startsWith("--") || t.startsWith("/*")) continue;
    const quoted = m[2] !== undefined || m[3] !== undefined;
    const name = quoted ? (m[2]?.replaceAll('""', '"') ?? m[3]!.replaceAll("``", "`")) : t;
    out.push({ text: t.startsWith("'") || m[1] ? "''" : t, name, quoted, start: m.index, end: m.index + t.length });
  }
  return out;
}
const upper = (t: Token | undefined) => (t && !t.quoted ? t.text.toUpperCase() : "");
const isName = (t: Token | undefined): t is Token => t !== undefined && (t.quoted || /^[\p{L}_]/u.test(t.text));

const AFTER_TABLE = new Set("ON USING WHERE GROUP ORDER HAVING LIMIT OFFSET JOIN INNER LEFT RIGHT FULL CROSS NATURAL UNION EXCEPT INTERSECT SET VALUES SELECT FETCH FOR WINDOW RETURNING DEFAULT WHEN AS TABLESAMPLE LATERAL WITH DO".split(" "));
const TABLE_WORDS = new Set("FROM JOIN UPDATE INTO TABLE TRUNCATE DESCRIBE REFERENCES".split(" "));

/** Tables a statement names, with their aliases */
export function references(list: Token[]): Reference[] {
  const out: Reference[] = [];
  for (let i = 0; i < list.length; i++) {
    if (!["FROM", "JOIN", "UPDATE", "INTO"].includes(upper(list[i]))) continue;
    const from = upper(list[i]) === "FROM";
    let j = i + 1;
    for (;;) {
      while (["ONLY", "LATERAL", "IGNORE", "LOW_PRIORITY"].includes(upper(list[j]))) j++;
      if (!isName(list[j]) || AFTER_TABLE.has(upper(list[j]))) break;
      let schema = "";
      let table = list[j]!.name;
      j++;
      while (list[j]?.text === "." && isName(list[j + 1])) {
        schema = table;
        table = list[j + 1]!.name;
        j += 2;
      }
      let alias = "";
      if (upper(list[j]) === "AS") j++;
      if (isName(list[j]) && !AFTER_TABLE.has(upper(list[j])) && list[j]!.text !== "(") {
        alias = list[j]!.name;
        j++;
      }
      out.push({ schema, table, alias });
      // A FROM list continues after a comma.
      if (!from || list[j]?.text !== ",") break;
      j++;
    }
  }
  return out;
}
export const cteNames = (list: Token[]) => list.flatMap((t, i) => (isName(t) && upper(list[i + 1]) === "AS" && (list[i + 2]?.text === "(" || upper(list[i + 2]) === "MATERIALIZED" || upper(list[i + 2]) === "NOT") && ["WITH", "RECURSIVE", ","].includes(upper(list[i - 1])) ? [t.name] : []));

/** The part between semicolons around the cursor. Good enough for suggestions. */
export function around(sql: string, offset: number) {
  let start = 0;
  let end = sql.length;
  for (const t of tokens(sql)) {
    if (t.text !== ";") continue;
    if (t.end <= offset) start = t.end;
    else {
      end = t.start;
      break;
    }
  }
  return { text: sql.slice(start, end), offset: offset - start };
}

const KEYWORDS =
  "SELECT,FROM,WHERE,AND,OR,NOT,NULL,IS,IN,LIKE,BETWEEN,EXISTS,AS,ON,JOIN,LEFT JOIN,RIGHT JOIN,INNER JOIN,FULL JOIN,CROSS JOIN,GROUP BY,ORDER BY,HAVING,LIMIT,OFFSET,DISTINCT,UNION,UNION ALL,EXCEPT,INTERSECT,CASE,WHEN,THEN,ELSE,END,ASC,DESC,INSERT INTO,VALUES,UPDATE,SET,DELETE FROM,WITH,CREATE TABLE,CREATE INDEX,CREATE VIEW,ALTER TABLE,DROP TABLE,TRUNCATE,ADD COLUMN,PRIMARY KEY,FOREIGN KEY,REFERENCES,UNIQUE,CHECK,DEFAULT,CONSTRAINT,BEGIN,COMMIT,ROLLBACK,SAVEPOINT,EXPLAIN,OVER,PARTITION BY,WINDOW,USING,TRUE,FALSE,INTERVAL,CAST".split(",");
const ENGINE_WORDS: Record<string, string> = {
  postgres: "RETURNING,ILIKE,LATERAL,ON CONFLICT,DO NOTHING,EXCLUDED,MATERIALIZED,REFRESH,VACUUM,ANALYZE,NULLS LAST,FILTER,ARRAY,JSONB",
  sqlite: "RETURNING,GLOB,PRAGMA,VACUUM,REINDEX,REPLACE,AUTOINCREMENT,WITHOUT ROWID,STRICT,ATTACH,DETACH",
  mysql: "SHOW,DESCRIBE,REPLACE,ON DUPLICATE KEY UPDATE,ENGINE,AUTO_INCREMENT,STRAIGHT_JOIN,REGEXP",
};
const FUNCTIONS =
  "count sum avg min max coalesce nullif lower upper length trim substr replace round abs row_number rank dense_rank lag lead first_value last_value".split(" ");
const ENGINE_FUNCTIONS: Record<string, string> = {
  postgres: "now date_trunc extract to_char to_date string_agg array_agg jsonb_agg jsonb_build_object jsonb_array_elements unnest generate_series gen_random_uuid greatest least concat concat_ws split_part regexp_replace age left right",
  sqlite: "date time datetime julianday strftime unixepoch group_concat json_extract json_each ifnull iif printf total typeof instr random hex",
  mysql: "now curdate date_format date_add date_sub datediff group_concat json_extract json_unquote ifnull if concat concat_ws greatest least uuid unix_timestamp from_unixtime left right",
};

export interface Known {
  engine: Engine;
  /** Schema that is searched for names without one */
  schema: string;
  schemas: string[];
  /** Structure of the tables in the schemas read so far */
  tables: TableDetail[];
  keywordCase: "upper" | "lower" | "preserve";
}

const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

/** The qualifier before the cursor, such as `u` in `u.na`, and where the word being typed starts */
export function qualifier(before: string): { path: string[]; word: string } {
  const list = tokens(before);
  let i = list.length - 1;
  let word = "";
  if (isName(list[i]) && list[i]!.end === before.length) word = list[i--]!.name;
  const path: string[] = [];
  while (list[i]?.text === "." && isName(list[i - 1])) {
    path.unshift(list[i - 1]!.name);
    i -= 2;
  }
  return { path, word };
}

export function suggest(sql: string, offset: number, known: Known): Suggestion[] {
  const { engine, schema, tables, keywordCase } = known;
  const st = around(sql, offset);
  const before = st.text.slice(0, st.offset);
  const list = tokens(st.text);
  const past = tokens(before);
  // Inside of a string or a comment there is nothing to suggest.
  const last = past.at(-1);
  if (last?.text === "''" && !/['$]\s*$/.test(before)) return [];
  if (/--[^\n]*$/.test(before) && last && last.end <= before.lastIndexOf("--")) return [];

  const refs = references(list);
  const { path, word } = qualifier(before);
  const findTable = (s: string, t: string) => tables.find((x) => same(x.name, t) && same(x.schema, s || schema)) ?? (s ? undefined : tables.find((x) => same(x.name, t)));
  const columns = (t: TableDetail, rank: number, prefix = "") =>
    t.columns.map((c): Suggestion => ({ label: c.name, insert: prefix + ident(engine, c.name), kind: "column", detail: `${c.typeName}  ${t.name}`, doc: c.comment ?? undefined, rank }));
  const table = (t: TableDetail, rank: number, full: boolean): Suggestion => ({
    label: t.name,
    insert: full ? `${ident(engine, t.schema)}.${ident(engine, t.name)}` : ident(engine, t.name),
    kind: t.kind === "table" || t.kind === "partitionedTable" ? "table" : "view",
    detail: t.schema,
    doc: t.comment ?? undefined,
    rank,
  });

  if (path.length) {
    const q = path.at(-1)!;
    const ref = path.length === 1 ? refs.find((r) => same(r.alias, q)) ?? refs.find((r) => !r.alias && same(r.table, q)) : undefined;
    if (ref) {
      const t = findTable(ref.schema, ref.table);
      return t ? columns(t, 0) : [];
    }
    if (path.length === 2) {
      const t = findTable(path[0]!, q);
      return t ? columns(t, 0) : [];
    }
    const inside = tables.filter((t) => same(t.schema, q)).map((t) => table(t, 0, false));
    const t = findTable("", q);
    return [...inside, ...(t && !inside.length ? columns(t, 0) : [])];
  }

  const before1 = past[past.length - 1 - (word ? 1 : 0)];
  const prev = upper(before1);
  const out: Suggestion[] = [];
  const schemaItems = known.schemas.map((s): Suggestion => ({ label: s, insert: ident(engine, s), kind: "schema", detail: "Schema", rank: 6 }));
  const tableItems = tables.map((t) => table(t, same(t.schema, schema) ? 1 : 5, !same(t.schema, schema)));
  const ctes = cteNames(list).map((n): Suggestion => ({ label: n, insert: ident(engine, n), kind: "cte", detail: "WITH", rank: 0 }));

  if (prev === "ON" || (["AND"].includes(prev) && /\bON\b[^;]*$/i.test(before) && !/\bWHERE\b[^;]*$/i.test(before.slice(before.toUpperCase().lastIndexOf(" ON "))))) out.push(...joins(refs, findTable, engine));
  const inTables = TABLE_WORDS.has(prev) || (prev === "," && /\bFROM\s+[^()]*,\s*\w*$/i.test(before) && !/\b(WHERE|GROUP|ORDER|ON|SET)\b[^()]*$/i.test(before.slice(before.toUpperCase().lastIndexOf("FROM"))));
  if (inTables) return [...ctes, ...tableItems, ...schemaItems];

  const several = refs.length > 1;
  for (const r of refs) {
    const t = findTable(r.schema, r.table);
    if (!t) continue;
    // With several tables the name says where the column comes from.
    out.push(...columns(t, 0, several ? `${ident(engine, r.alias || r.table)}.` : ""));
  }
  for (const r of refs) if (r.alias) out.push({ label: r.alias, insert: ident(engine, r.alias), kind: "table", detail: r.table, rank: 2 });
  out.push(...ctes.map((c) => ({ ...c, rank: 3 })), ...tableItems.map((t) => ({ ...t, rank: t.rank + 3 })));
  const key = engine === "mariadb" ? "mysql" : engine;
  const cased = (k: string) => (keywordCase === "lower" || (keywordCase === "preserve" && word !== "" && word === word.toLowerCase()) ? k.toLowerCase() : k);
  for (const k of new Set([...KEYWORDS, ...(ENGINE_WORDS[key] ?? "").split(",")])) if (k) out.push({ label: cased(k), insert: cased(k), kind: "keyword", rank: word ? 4 : 7 });
  for (const f of new Set([...FUNCTIONS, ...(ENGINE_FUNCTIONS[key] ?? "").split(" ")])) if (f) out.push({ label: f, insert: `${f}($0)`, kind: "function", detail: "Function", rank: 7 });
  return [...out, ...schemaItems.map((s) => ({ ...s, rank: 8 }))];
}

/** Conditions that follow from declared foreign keys */
function joins(refs: Reference[], find: (s: string, t: string) => TableDetail | undefined, e: Engine): Suggestion[] {
  const out: Suggestion[] = [];
  const last = refs.at(-1);
  if (!last) return out;
  const known = refs.map((r) => ({ r, t: find(r.schema, r.table) }));
  const b = known.at(-1)!;
  const name = (r: Reference) => ident(e, r.alias || r.table);
  for (const a of known.slice(0, -1)) {
    if (!a.t || !b.t) continue;
    for (const [x, y] of [[a, b], [b, a]] as const)
      for (const fk of x.t!.foreignKeys)
        if (same(fk.refTable, y.t!.name) && same(fk.refSchema, y.t!.schema)) {
          const text = fk.columns.map((c, i) => `${name(x.r)}.${ident(e, c)} = ${name(y.r)}.${ident(e, fk.refColumns[i] ?? "")}`).join(" AND ");
          out.push({ label: text, insert: text, kind: "join", detail: "Foreign key", rank: -1 });
        }
  }
  return out;
}
