// Everything about a diagram that does not need the screen: layout, guesses, geometry and image export.
import { graphlib, layout } from "@dagrejs/dagre";
import type { TableDetail } from "./types";

export type Mode = "all" | "keys" | "none";
export interface Relation {
  id: string;
  from: { table: string; column: string };
  to: { table: string; column: string };
}
export interface Doc {
  positions: Record<string, { x: number; y: number }>;
  hidden: string[];
  /** Relations the user drew. The database knows nothing about them. */
  relations: Relation[];
  columns: Mode;
  /** More schemas than the one of the tab */
  schemas: string[];
}
export const emptyDoc: Doc = { positions: {}, hidden: [], relations: [], columns: "all", schemas: [] };

/** A new diagram starts with the tables. Views, among them those of extensions, are one click away in the list. */
export function startHidden(list: TableDetail[]) {
  const views = list.filter((t) => /view/i.test(t.kind) || t.extension);
  return views.length < list.length ? views.map(tableId) : [];
}

/** A foreign key, a relation the user drew, or a guess from column names. They always look different. */
export type Kind = "declared" | "own" | "guess";
export interface Link {
  id: string;
  kind: Kind;
  from: string;
  to: string;
  fromColumns: string[];
  toColumns: string[];
  /** At most one row on the referring side */
  single: boolean;
  optional: boolean;
  name: string | null;
}
export const KIND_LABELS: Record<Kind, string> = { declared: "Foreign key", own: "Drawn by you", guess: "Guess from names" };
export const LINK_STYLE: Record<Kind, { color: string; width: number; dash: string }> = {
  declared: { color: "--series-1", width: 1.5, dash: "" },
  own: { color: "--series-2", width: 1.5, dash: "7 4" },
  guess: { color: "--faint", width: 1.25, dash: "2 4" },
};

export const tableId = (t: { schema: string; name: string }) => `${t.schema}.${t.name}`;
export const WIDTH = 230;
export const HEAD = 30;
export const ROW = 21;

export const isKey = (t: TableDetail, column: string) => Boolean(t.primaryKey?.columns.includes(column) || t.foreignKeys.some((f) => f.columns.includes(column)));
export const shownColumns = (t: TableDetail, mode: Mode, extra: Set<string>) => (mode === "none" ? [] : mode === "all" ? t.columns : t.columns.filter((c) => isKey(t, c.name) || extra.has(`${tableId(t)}\u0000${c.name}`)));
export const nodeHeight = (rows: number) => HEAD + rows * ROW + (rows ? 4 : 0);

const unique = (t: TableDetail, columns: string[]) => {
  const same = (k: string[]) => k.length === columns.length && k.every((c) => columns.includes(c));
  return Boolean((t.primaryKey && same(t.primaryKey.columns)) || t.uniques.some((u) => same(u.columns)) || t.indexes.some((i) => i.unique && same(i.columns) && !/\bwhere\b/i.test(i.definition)));
};

export function links(tables: TableDetail[], relations: Relation[]): Link[] {
  const by = new Map(tables.map((t) => [tableId(t), t]));
  const out: Link[] = [];
  for (const t of tables)
    t.foreignKeys.forEach((f, i) => {
      const to = `${f.refSchema}.${f.refTable}`;
      if (by.has(to)) out.push({ id: `fk:${tableId(t)}:${f.name ?? i}`, kind: "declared", from: tableId(t), to, fromColumns: f.columns, toColumns: f.refColumns, single: unique(t, f.columns), optional: f.columns.some((c) => t.columns.find((x) => x.name === c)?.nullable), name: f.name });
    });
  for (const r of relations) {
    const [a, b] = [by.get(r.from.table), by.get(r.to.table)];
    // The table or column may be gone by now.
    if (a?.columns.some((c) => c.name === r.from.column) && b?.columns.some((c) => c.name === r.to.column)) out.push({ id: `own:${r.id}`, kind: "own", from: r.from.table, to: r.to.table, fromColumns: [r.from.column], toColumns: [r.to.column], single: unique(a, [r.from.column]), optional: false, name: null });
  }
  return out;
}

const singular = (n: string) => n.replace(/ies$/, "y").replace(/(ss|sh|ch|x|z)es$/, "$1").replace(/([^s])s$/, "$1");
/** Relations that column names suggest, such as `customer_id` and `customers.id`. Only a hint for people. */
export function guesses(tables: TableDetail[], known: Link[]): Link[] {
  const have = new Set(known.flatMap((l) => l.fromColumns.map((c) => `${l.from}\u0000${c}`)));
  const names = new Map<string, TableDetail>();
  for (const t of tables) if (t.kind === "table" && t.primaryKey?.columns.length === 1) names.set(`${t.schema}.${singular(t.name.toLowerCase())}`, t);
  const family = (type: string) => (/int|serial|numeric|decimal/i.test(type) ? "number" : /char|text/i.test(type) ? "text" : type.toLowerCase());
  const out: Link[] = [];
  for (const t of tables) {
    if (t.kind !== "table") continue;
    for (const c of t.columns) {
      const base = /^(.+?)_?id$/i.exec(c.name.replace(/([a-z])([A-Z])/g, "$1_$2"))?.[1]?.toLowerCase();
      if (!base || have.has(`${tableId(t)}\u0000${c.name}`)) continue;
      const target = names.get(`${t.schema}.${singular(base)}`);
      const key = target?.primaryKey?.columns[0];
      if (!target || !key || target === t || t.primaryKey?.columns.join() === c.name) continue;
      if (family(target.columns.find((x) => x.name === key)?.typeName ?? "") !== family(c.typeName)) continue;
      out.push({ id: `guess:${tableId(t)}:${c.name}`, kind: "guess", from: tableId(t), to: tableId(target), fromColumns: [c.name], toColumns: [key], single: unique(t, [c.name]), optional: c.nullable, name: null });
    }
  }
  return out;
}

export interface Box {
  id: string;
  height: number;
}
/** Tables that belong together from left to right, and those without relations in rows below */
export function arrange(boxes: Box[], list: Link[]): Doc["positions"] {
  const size = new Map(boxes.map((b) => [b.id, b.height]));
  const used = list.filter((l) => size.has(l.from) && size.has(l.to) && l.from !== l.to);
  const linked = new Set(used.flatMap((l) => [l.from, l.to]));
  const out: Doc["positions"] = {};
  let [right, bottom] = [0, 0];
  if (linked.size) {
    const g = new graphlib.Graph({ multigraph: true });
    g.setGraph({ rankdir: "LR", nodesep: 28, ranksep: 110, marginx: 0, marginy: 0 });
    g.setDefaultEdgeLabel(() => ({}));
    for (const id of linked) g.setNode(id, { width: WIDTH, height: size.get(id)! });
    // The referenced table comes first.
    for (const l of used) g.setEdge(l.to, l.from, {}, l.id);
    layout(g);
    for (const id of linked) {
      const n = g.node(id) as { x: number; y: number };
      const h = size.get(id)!;
      out[id] = { x: Math.round(n.x - WIDTH / 2), y: Math.round(n.y - h / 2) };
      right = Math.max(right, n.x + WIDTH / 2);
      bottom = Math.max(bottom, n.y + h / 2);
    }
  }
  const rest = boxes.filter((b) => !linked.has(b.id)).sort((a, b) => a.height - b.height || a.id.localeCompare(b.id));
  const columns = Math.max(Math.ceil(Math.sqrt(rest.length * 1.5)), Math.floor(right / (WIDTH + 40)), 1);
  let y = linked.size ? bottom + 60 : 0;
  for (let i = 0; i < rest.length; i += columns) {
    const line = rest.slice(i, i + columns);
    line.forEach((b, j) => (out[b.id] = { x: j * (WIDTH + 40), y }));
    y += Math.max(...line.map((b) => b.height)) + 40;
  }
  return out;
}
/** Tables that are new get a place below the others, and nothing the user arranged moves. */
export function place(boxes: Box[], list: Link[], kept: Doc["positions"]): Doc["positions"] {
  const fresh = boxes.filter((b) => !kept[b.id]);
  if (!fresh.length) return kept;
  const old = boxes.filter((b) => kept[b.id]);
  if (!old.length) return { ...kept, ...arrange(boxes, list) };
  const bottom = Math.max(...old.map((b) => kept[b.id]!.y + b.height)) + 60;
  const left = Math.min(...old.map((b) => kept[b.id]!.x));
  const more = arrange(fresh, list);
  return { ...kept, ...Object.fromEntries(Object.entries(more).map(([id, p]) => [id, { x: p.x + left, y: p.y + bottom }])) };
}

export type Side = "l" | "r";
export function sides(a: { x: number }, b: { x: number }): [Side, Side] {
  if (b.x > a.x + WIDTH + 10) return ["r", "l"];
  if (b.x + WIDTH + 10 < a.x) return ["l", "r"];
  return ["r", "r"];
}

// ---- image ----

export interface Drawn {
  table: TableDetail;
  x: number;
  y: number;
  rows: TableDetail["columns"];
}
const esc = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);
/** The y position of a column inside its table. Without a row of its own it is the title. */
export const anchorY = (rows: { name: string }[], column: string | undefined) => {
  const i = rows.findIndex((c) => c.name === column);
  return i < 0 ? HEAD / 2 : HEAD + i * ROW + ROW / 2;
};

export function toSvg(drawn: Drawn[], list: Link[], title: string, color: (name: string) => string, withSchema: boolean): { svg: string; width: number; height: number } {
  const pad = 30;
  const h = (d: Drawn) => nodeHeight(d.rows.length);
  const x0 = Math.min(...drawn.map((d) => d.x)) - pad;
  const y0 = Math.min(...drawn.map((d) => d.y)) - pad - 24;
  const width = Math.max(520, Math.max(...drawn.map((d) => d.x + WIDTH)) + pad - x0);
  const height = Math.max(...drawn.map((d) => d.y + h(d))) + pad + 30 - y0;
  // About as wide as the letters are. Exact sizes depend on the font of the reader.
  const cut = (s: string, px: number, size: number) => {
    const n = Math.floor(px / (size * 0.56));
    return s.length > n ? `${s.slice(0, Math.max(1, n - 1))}…` : s;
  };
  const text = (s: string, x: number, y: number, size: number, fill: string, more = "") => `<text x="${x}" y="${y}" font-size="${size}" fill="${color(fill)}" ${more}>${esc(s)}</text>`;
  const line = (k: Kind) => `fill="none" stroke="${color(LINK_STYLE[k].color)}" stroke-width="${LINK_STYLE[k].width}"${LINK_STYLE[k].dash ? ` stroke-dasharray="${LINK_STYLE[k].dash}"` : ""}`;
  const by = new Map(drawn.map((d) => [tableId(d.table), d]));
  const parts: string[] = [];
  for (const l of list) {
    const [a, b] = [by.get(l.from), by.get(l.to)];
    if (!a || !b) continue;
    const [sa, sb] = l.from === l.to ? (["r", "r"] as const) : sides(a, b);
    const end = (d: Drawn, s: Side, col?: string) => ({ x: d.x + (s === "r" ? WIDTH : 0), y: d.y + anchorY(d.rows, col), dir: s === "r" ? 1 : -1 });
    const [p, q] = [end(a, sa, l.fromColumns[0]), end(b, sb, l.toColumns[0])];
    const bend = Math.max(40, Math.abs(q.x - p.x) / 2);
    parts.push(`<path d="M${p.x} ${p.y} C${p.x + p.dir * bend} ${p.y} ${q.x + q.dir * bend} ${q.y} ${q.x} ${q.y}" ${line(l.kind)}/>`);
    const solid = `fill="none" stroke="${color(LINK_STYLE[l.kind].color)}" stroke-width="1.5"`;
    if (!l.single) parts.push(`<path d="M${p.x} ${p.y - 5} L${p.x + p.dir * 9} ${p.y} L${p.x} ${p.y + 5}" ${solid}/>`);
    else parts.push(`<path d="M${p.x + p.dir * 6} ${p.y - 5} v10" ${solid}/>`);
    parts.push(`<path d="M${q.x + q.dir * 6} ${q.y - 5} v10" ${solid}/>`);
  }
  for (const d of drawn) {
    const t = d.table;
    parts.push(`<rect x="${d.x}" y="${d.y}" width="${WIDTH}" height="${h(d)}" rx="4" fill="${color("--surface")}" stroke="${color("--strong")}"/>`);
    parts.push(text(cut(withSchema ? `${t.schema}.${t.name}` : t.name, WIDTH - 20, 12.5), d.x + 10, d.y + 19, 12.5, "--foreground", 'font-weight="600"'));
    if (d.rows.length) parts.push(`<path d="M${d.x} ${d.y + HEAD} h${WIDTH}" stroke="${color("--border")}"/>`);
    d.rows.forEach((c, i) => {
      const y = d.y + HEAD + i * ROW + 15;
      const pk = t.primaryKey?.columns.includes(c.name);
      const mark = pk ? "PK" : t.foreignKeys.some((f) => f.columns.includes(c.name)) ? "FK" : "";
      if (mark) parts.push(text(mark, d.x + 10, y, 9, pk ? "--warn" : "--series-1", 'font-weight="600"'));
      parts.push(text(cut(c.name, 108, 11.5), d.x + 30, y, 11.5, "--foreground"));
      parts.push(text(cut(c.typeName + (c.nullable ? "?" : ""), 82, 10.5), d.x + WIDTH - 8, y, 10.5, "--muted", 'text-anchor="end"'));
    });
  }
  parts.push(text(title, x0 + pad, y0 + 26, 14, "--foreground", 'font-weight="600"'));
  const kinds = [...new Set(list.map((l) => l.kind))];
  kinds.forEach((k, i) => {
    const x = x0 + pad + i * 150;
    const y = y0 + height - 18;
    parts.push(`<path d="M${x} ${y} h26" ${line(k)}/>`, text(KIND_LABELS[k], x + 32, y + 4, 11, "--muted"));
  });
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="${x0} ${y0} ${width} ${height}" font-family="-apple-system, 'Segoe UI', Cantarell, 'Noto Sans', sans-serif"><rect x="${x0}" y="${y0}" width="${width}" height="${height}" fill="${color("--background")}"/>${parts.join("")}</svg>`;
  return { svg, width, height };
}

/** Base64 text of a PNG */
export async function toPng({ svg, width, height }: { svg: string; width: number; height: number }): Promise<string> {
  // Browsers limit how large a canvas can be.
  const scale = Math.min(2, 12000 / width, 12000 / height, Math.sqrt(60e6 / (width * height)));
  const img = new Image();
  img.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
  await img.decode();
  const canvas = document.createElement("canvas");
  canvas.width = Math.ceil(width * scale);
  canvas.height = Math.ceil(height * scale);
  const c = canvas.getContext("2d");
  if (!c) throw new Error("The image could not be drawn.");
  c.drawImage(img, 0, 0, canvas.width, canvas.height);
  const data = canvas.toDataURL("image/png");
  if (!data.startsWith("data:image/png;base64,")) throw new Error("The image could not be created.");
  return data.slice(22);
}
