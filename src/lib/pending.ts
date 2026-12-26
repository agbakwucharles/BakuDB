// Row changes that were made in a grid but not sent yet
import { isShortened, toEdit } from "./cells";
import type { Cell, Column, Edit, Page, Row, RowChange, Values } from "./types";

export interface Update {
  key: Values;
  /** What was on screen before, for the changed columns */
  original: Values;
  values: Values;
}
export interface Removal {
  key: Values;
  original: Values;
}
export interface Pending {
  inserts: { id: string; values: Values }[];
  updates: Record<string, Update>;
  deletes: Record<string, Removal>;
}
export const nothing: Pending = { inserts: [], updates: {}, deletes: {} };
export const pendingCount = (p: Pending) => p.inserts.length + Object.keys(p.updates).length + Object.keys(p.deletes).length;

export const rowId = (key: Row) => JSON.stringify(key);
const keyValues = (columns: string[], key: Row): Values => Object.fromEntries(columns.map((c, i) => [c, toEdit(key[i] ?? null)]));
const sameEdit = (a: Edit, b: Edit) => a.t === b.t && ("v" in a ? a.v : "") === ("v" in b ? b.v : "");

export function setCell(p: Pending, page: Page, keyColumns: string[], row: number, col: number, v: Edit): Pending {
  const key = page.keys[row]!;
  const id = rowId(key);
  const name = page.columns[col]!.name;
  const old = page.rows[row]![col] ?? null;
  const now = p.updates[id] ?? { key: keyValues(keyColumns, key), original: {}, values: {} };
  const values = { ...now.values };
  const original = { ...now.original };
  if (!isShortened(old) && sameEdit(toEdit(old), v)) {
    // Back to what is stored: nothing to do.
    delete values[name];
    delete original[name];
  } else {
    values[name] = v;
    // A shortened value cannot be compared.
    if (!isShortened(old)) original[name] = toEdit(old);
  }
  const updates = { ...p.updates };
  if (Object.keys(values).length) updates[id] = { ...now, original, values };
  else delete updates[id];
  return { ...p, updates };
}
export const setNew = (p: Pending, id: string, name: string, v: Edit): Pending => ({ ...p, inserts: p.inserts.map((i) => (i.id === id ? { ...i, values: v.t === "default" ? without(i.values, name) : { ...i.values, [name]: v } } : i)) });
const without = (v: Values, name: string) => Object.fromEntries(Object.entries(v).filter(([k]) => k !== name));

export function toggleDelete(p: Pending, page: Page, keyColumns: string[], rows: number[]): Pending {
  const deletes = { ...p.deletes };
  const updates = { ...p.updates };
  const all = rows.every((r) => deletes[rowId(page.keys[r]!)]);
  for (const r of rows) {
    const id = rowId(page.keys[r]!);
    if (all) delete deletes[id];
    else {
      delete updates[id];
      deletes[id] = { key: keyValues(keyColumns, page.keys[r]!), original: Object.fromEntries(page.columns.flatMap((c, i) => (isShortened(page.rows[r]![i] ?? null) ? [] : [[c.name, toEdit(page.rows[r]![i] ?? null)]]))) };
    }
  }
  return { ...p, updates, deletes };
}
/** Values of a row as a new one, without what the database fills in */
export function copyRow(page: Page, row: number, skip: Set<string>): Values {
  return Object.fromEntries(page.columns.flatMap((c, i) => {
    const v = page.rows[row]![i] ?? null;
    return skip.has(c.name) || v === null || isShortened(v) ? [] : [[c.name, toEdit(v)]];
  }));
}

/** Deletions first, so a new row can take over a unique value. */
export const toChanges = (p: Pending): RowChange[] => [
  ...Object.values(p.deletes).map((d): RowChange => ({ kind: "delete", ...d })),
  ...Object.values(p.updates).map((u): RowChange => ({ kind: "update", ...u })),
  ...p.inserts.map((i): RowChange => ({ kind: "insert", values: i.values })),
];

const editCell = (e: Edit): Cell => (e.t === "text" ? e.v : e.t === "hex" ? { b: e.v.slice(0, 2048), n: e.v.length / 2 } : null);
/** Rows as they would look after the changes: new ones first, then the page */
export function overlay(p: Pending, page: Page): { rows: Row[]; edits: (Values | undefined)[] } {
  const edits: (Values | undefined)[] = [];
  const rows: Row[] = p.inserts.map((i) => {
    edits.push(i.values);
    return page.columns.map((c) => (i.values[c.name] ? editCell(i.values[c.name]!) : null));
  });
  page.rows.forEach((r, n) => {
    const u = p.updates[rowId(page.keys[n]!)]?.values;
    edits.push(u);
    rows.push(u ? r.map((v, i) => (u[page.columns[i]!.name] ? editCell(u[page.columns[i]!.name]!) : v)) : r);
  });
  return { rows, edits };
}

const say = (e: Edit) => (e.t === "null" ? "NULL" : e.t === "default" ? "DEFAULT" : e.v.length > 60 ? `${e.v.slice(0, 60)}…` : e.v);
export const describe = (p: Pending) => {
  const key = (k: Values) => Object.entries(k).map(([n, v]) => `${n} = ${say(v)}`).join(", ");
  return [
    ...p.inserts.map((i) => ({ kind: "insert", text: Object.entries(i.values).map(([n, v]) => `${n}: ${say(v)}`).join(", ") || "Default values" })),
    ...Object.values(p.updates).map((u) => ({ kind: "update", text: `${key(u.key)}: ${Object.entries(u.values).map(([n, v]) => `${n} → ${say(v)}`).join(", ")}` })),
    ...Object.values(p.deletes).map((d) => ({ kind: "delete", text: key(d.key) })),
  ];
};

/** What is wrong with a value before the database sees it. `null` if nothing is known to be wrong. */
export function problem(v: Edit, c: Pick<Column, "category" | "typeName"> & { nullable?: boolean }): string | null {
  if (v.t === "null") return c.nullable === false ? "This column is required." : null;
  if (v.t !== "text") return null;
  const s = v.v.trim();
  switch (c.category) {
    case "number":
      return /^[+-]?(\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?$|^-?(NaN|Infinity)$/i.test(s) ? null : "This is not a number.";
    case "bool":
      return /^(t|f|true|false|yes|no|on|off|0|1)$/i.test(s) ? null : "Enter true or false.";
    case "json":
      try {
        JSON.parse(v.v);
        return null;
      } catch {
        return "This is not valid JSON.";
      }
    case "uuid":
      return /^\{?[0-9a-f]{8}-?([0-9a-f]{4}-?){3}[0-9a-f]{12}\}?$/i.test(s) ? null : "This is not a UUID.";
    default:
      return null;
  }
}
