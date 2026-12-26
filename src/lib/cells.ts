// Values stay text from the server to the clipboard, so numbers never lose digits.
import type { Category, Cell, Column, Edit, Engine, Row } from "./types";
import { literal, qualified, quote } from "./sql";

export const isBinary = (c: Cell): c is { b: string; n: number } => typeof c === "object" && c !== null && "b" in c;
export const isShortened = (c: Cell) => typeof c === "object" && c !== null && ("t" in c || c.n * 2 > c.b.length);
/** Text of a cell. `null` only for NULL. Binary data reads as `0x…`. */
export function cellText(c: Cell | undefined): string | null {
  if (c === null || c === undefined) return null;
  if (typeof c === "string") return c;
  return "b" in c ? `0x${c.b}` : c.t;
}
export const toEdit = (c: Cell): Edit => (c === null ? { t: "null" } : typeof c === "string" ? { t: "text", v: c } : "b" in c ? { t: "hex", v: c.b } : { t: "text", v: c.t });

const WHOLE = /^-?\d+$/;
function compareNumbers(a: string, b: string) {
  if (WHOLE.test(a) && WHOLE.test(b)) {
    const [x, y] = [BigInt(a), BigInt(b)];
    return x < y ? -1 : x > y ? 1 : 0;
  }
  const d = Number(a) - Number(b);
  return Number.isNaN(d) || d === 0 ? a.localeCompare(b) : d;
}
/** Missing values sort last in both directions, which the caller ensures. */
export function compareCells(a: Cell, b: Cell, category: Category) {
  const [x, y] = [cellText(a) ?? "", cellText(b) ?? ""];
  return category === "number" ? compareNumbers(x, y) : x < y ? -1 : x > y ? 1 : 0;
}

/** Short form for a grid cell */
export function display(c: Cell, category: Category, dates: "iso" | "local"): string {
  if (c === null) return "NULL";
  if (typeof c === "object" && "b" in c) return c.n === 0 ? "empty" : `0x${c.b.slice(0, 32)}${c.n > 16 ? "…" : ""}`;
  const s = typeof c === "string" ? c : c.t;
  if (category === "date" && dates === "local") return localDate(s);
  const line = s.length > 400 ? `${s.slice(0, 400)}…` : s;
  return line.includes("\n") ? line.replace(/\r?\n/g, " ⏎ ") : line;
}
/** Only the notation changes. A time without a zone is not moved to another one. */
export function localDate(s: string) {
  const m = /^(\d{4})-(\d\d)-(\d\d)(?:[ T](\d\d):(\d\d)(?::(\d\d)(?:\.\d+)?)?)?(.*)$/.exec(s);
  if (!m) return s;
  const [, y, mo, d, h, mi, sec, zone] = m;
  const date = new Date(Date.UTC(Number(y), Number(mo) - 1, Number(d), Number(h ?? 0), Number(mi ?? 0), Number(sec ?? 0)));
  if (Number.isNaN(date.getTime())) return s;
  const day = date.toLocaleDateString(undefined, { timeZone: "UTC", dateStyle: "medium" });
  return h === undefined ? day : `${day}, ${date.toLocaleTimeString(undefined, { timeZone: "UTC" })}${zone ? ` ${zone.trim()}` : ""}`;
}

/** Indents JSON without parsing numbers, so long ones keep every digit. `null` if it is not JSON. */
export function prettyJson(s: string, indent = 2): string | null {
  try {
    JSON.parse(s);
  } catch {
    return null;
  }
  let out = "";
  let depth = 0;
  const line = () => `\n${" ".repeat(depth * indent)}`;
  for (const [t] of s.matchAll(/"(?:[^"\\]|\\.)*"|[{}[\],:]|[^\s{}[\],:"]+/g)) {
    if (t === "{" || t === "[") {
      depth++;
      out += t + line();
    } else if (t === "}" || t === "]") {
      depth--;
      // An empty object or list stays on one line.
      out = /[{[]\s*$/.test(out) ? out.trimEnd() + t : out + line() + t;
    } else out += t === "," ? t + line() : t === ":" ? ": " : t;
  }
  return out;
}

export type CopyFormat = "tsv" | "tsvHeader" | "csv" | "json" | "insert" | "in" | "markdown";
const csv = (s: string, sep: string) => (s.includes(sep) || /["\n\r]/.test(s) ? `"${s.replaceAll('"', '""')}"` : s);

export function copyText(rows: Row[], columns: Column[], format: CopyFormat, target?: { engine: Engine; schema: string; table: string }): string {
  const text = rows.map((r) => r.map(cellText));
  const names = columns.map((c) => c.name);
  switch (format) {
    case "tsv":
      return text.map((r) => r.map((v) => csv(v ?? "", "\t")).join("\t")).join("\n");
    case "tsvHeader":
      return [names, ...text].map((r) => r.map((v) => csv(v ?? "", "\t")).join("\t")).join("\n");
    case "csv":
      return [names, ...text].map((r) => r.map((v) => csv(v ?? "", ",")).join(",")).join("\n");
    case "markdown": {
      const cell = (v: string | null) => (v ?? "NULL").replaceAll("|", "\\|").replace(/\r?\n/g, "<br>");
      return [names.map(cell), names.map(() => "---"), ...text.map((r) => r.map(cell))].map((r) => `| ${r.join(" | ")} |`).join("\n");
    }
    case "json":
      return `[\n${text.map((r) => `  {${r.map((v, i) => `${JSON.stringify(names[i])}: ${jsonValue(v, columns[i]!.category)}`).join(", ")}}`).join(",\n")}\n]`;
    case "in":
      return `(${[...new Set(rows.flatMap((r) => r.map((c, i) => (c === null ? null : literal(target?.engine ?? "postgres", c, columns[i]!.category)))))].filter((v) => v !== null).join(", ")})`;
    case "insert": {
      const e = target?.engine ?? "postgres";
      const name = target ? qualified(e, target.schema, target.table) : "table_name";
      return rows.map((r) => `INSERT INTO ${name} (${names.map((n) => quote(e, n)).join(", ")}) VALUES (${r.map((c, i) => literal(e, c, columns[i]!.category)).join(", ")});`).join("\n");
    }
  }
}
function jsonValue(v: string | null, c: Category) {
  if (v === null) return "null";
  if (c === "number" && /^-?(0|[1-9]\d*)(\.\d+)?([eE][+-]?\d+)?$/.test(v)) return v;
  if (c === "bool" && /^(t|f|true|false)$/i.test(v)) return /^t/i.test(v) ? "true" : "false";
  if (c === "json" && prettyJson(v) !== null) return v;
  return JSON.stringify(v);
}

/** Splits what a spreadsheet puts on the clipboard. */
export function parseTsv(s: string): string[][] {
  const rows: string[][] = [[]];
  let [cell, quoted] = ["", false];
  const text = s.replace(/\r\n?/g, "\n").replace(/\n$/, "");
  for (let i = 0; i < text.length; i++) {
    const c = text[i]!;
    if (quoted) {
      if (c === '"' && text[i + 1] === '"') {
        cell += '"';
        i++;
      } else if (c === '"') quoted = false;
      else cell += c;
    } else if (c === '"' && cell === "") quoted = true;
    else if (c === "\t" || c === "\n") {
      rows.at(-1)!.push(cell);
      cell = "";
      if (c === "\n") rows.push([]);
    } else cell += c;
  }
  rows.at(-1)!.push(cell);
  return rows;
}

export function hexDump(hex: string) {
  const out: string[] = [];
  for (let i = 0; i < hex.length; i += 32) {
    const part = hex.slice(i, i + 32).match(/../g) ?? [];
    const chars = part.map((h) => {
      const n = parseInt(h, 16);
      return n >= 32 && n < 127 ? String.fromCharCode(n) : ".";
    });
    out.push(`${(i / 2).toString(16).padStart(8, "0")}  ${part.join(" ").padEnd(47)}  ${chars.join("")}`);
  }
  return out.join("\n");
}
