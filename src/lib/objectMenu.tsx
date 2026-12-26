// What can be done with an object of a database. Only what the engine supports is offered.
import { Braces, ClipboardCopy, Code2, Download, Eraser, FileCode2, GitFork, Pencil, RefreshCw, Rows3, Star, TableProperties, Trash2, Upload } from "lucide-react";
import { copy, prompt } from "@/components/common";
import type { MenuItem } from "@/components/ui";
import { exportDialog } from "@/dialogs/ExportDialog";
import { importDialog } from "@/dialogs/ImportDialog";
import { previewChanges } from "@/dialogs/SqlPreview";
import { newView } from "@/dialogs/ViewDialog";
import { call } from "./api";
import * as meta from "./meta";
import { hasRows, ident, KINDS, qualified } from "./sql";
import type { Browse, ColumnDef, Favorite, ObjectInfo } from "./types";
import { attempt, engineOf, loadProfiles, newQuery, openTab, sqlInfo, useApp } from "@/store";

export const wholeTable = (schema: string, table: string): Browse => ({ schema, table, columns: [], filters: [], any: false, condition: "", sort: [], limit: 0, offset: 0 });

export function openObject(id: string, database: string, o: ObjectInfo, view?: string) {
  if (hasRows(o.kind)) return openTab({ kind: "table", title: o.name, profileId: id, database, schema: o.schema, object: o, view: view ?? "data" });
  return openTab({ kind: "object", title: o.name, profileId: id, database, schema: o.schema, object: o });
}

const sample = (c: ColumnDef) => (c.category === "number" ? "0" : c.category === "bool" ? "true" : c.category === "json" ? "'{}'" : c.category === "date" ? "'2026-01-01'" : "'text'");
export async function template(kind: "select" | "insert" | "update" | "delete", id: string, database: string, o: ObjectInfo) {
  const e = engineOf(useApp.getState().sessions[id])!;
  const t = await attempt(meta.table(id, database, o.schema, o.name));
  if (!t) return;
  const name = qualified(e, o.schema, o.name);
  const own = t.columns.filter((c) => !c.generated && !(c.identity ?? "").startsWith("always"));
  const key = (t.rowKey.columns.length ? t.rowKey.columns : t.columns.slice(0, 1).map((c) => c.name)).map((k) => `${ident(e, k)} = :${k.replace(/\W/g, "_")}`).join(" AND ");
  const sql = {
    select: `SELECT\n${t.columns.map((c) => `  ${ident(e, c.name)}`).join(",\n")}\nFROM ${name}\nLIMIT 100;`,
    insert: `INSERT INTO ${name} (${own.map((c) => ident(e, c.name)).join(", ")})\nVALUES (${own.map((c) => (c.default || c.identity ? "DEFAULT" : sample(c))).join(", ")});`,
    update: `UPDATE ${name}\nSET ${own.filter((c) => !t.primaryKey?.columns.includes(c.name)).map((c) => `${ident(e, c.name)} = ${sample(c)}`).join(",\n    ")}\nWHERE ${key};`,
    delete: `DELETE FROM ${name}\nWHERE ${key};`,
  }[kind];
  // SQLite does not know DEFAULT inside of a value list.
  newQuery({ profileId: id, database, schema: o.schema, title: o.name, sql: e === "sqlite" ? sql.replaceAll("DEFAULT", "NULL") : sql });
}

export function objectMenu(id: string, database: string, o: ObjectInfo): MenuItem[] {
  const s = useApp.getState();
  const session = s.sessions[id];
  const info = sqlInfo(session);
  if (!session || !info) return [];
  const cap = info.capabilities;
  const e = info.engine;
  const full = qualified(e, o.schema, o.name);
  const ro = session.profile.readOnly;
  const isTable = o.kind === "table";
  const rows = hasRows(o.kind);
  const at = { id, database };
  const fav: Favorite = { profileId: id, database, schema: o.schema, kind: o.kind, name: o.name };
  const isFav = s.favorites.some((f) => f.profileId === id && f.database === database && f.schema === o.schema && f.kind === o.kind && f.name === o.name);
  const saved = s.profiles.some((p) => p.profile.id === id);
  const table = { schema: o.schema, table: o.name };
  return [
    ...(rows
      ? [
          { label: "Open data", icon: <Rows3 />, onSelect: () => void openObject(id, database, o, "data") },
          { label: "Open structure", icon: <TableProperties />, onSelect: () => void openObject(id, database, o, "structure") },
        ]
      : [{ label: "Open definition", icon: <FileCode2 />, onSelect: () => void openObject(id, database, o) }]),
    ...(rows
      ? [
          {
            label: "New query",
            icon: <Code2 />,
            separated: true,
            items: [{ label: "SELECT", onSelect: () => void template("select", id, database, o) }, ...(isTable ? (["insert", "update", "delete"] as const).map((k) => ({ label: k.toUpperCase(), onSelect: () => void template(k, id, database, o) })) : [])],
          },
          ...(isTable ? [{ label: "Generate code…", icon: <Braces />, onSelect: () => void openTab({ kind: "code", title: `Code: ${o.name}`, profileId: id, database, schema: o.schema, object: o }) }] : []),
          { label: "Export…", icon: <Download />, onSelect: () => void exportDialog({ engine: e, name: o.name, all: { ...at, what: { kind: "table", browse: wholeTable(o.schema, o.name) }, label: "All rows" } }) },
        ]
      : []),
    ...(isTable
      ? [
          { label: "Import…", icon: <Upload />, disabled: ro, onSelect: () => void importDialog({ ...at, schema: o.schema, table: o.name }) },
          { label: "Show in diagram", icon: <GitFork />, onSelect: () => void openTab({ kind: "diagram", title: `Diagram: ${o.schema || database}`, profileId: id, database, schema: o.schema, view: o.name }) },
        ]
      : []),
    { label: "Copy name", icon: <ClipboardCopy />, separated: true, onSelect: () => void copy(o.name) },
    { label: "Copy qualified name", onSelect: () => void copy(full) },
    ...(rows && saved ? [{ label: isFav ? "Remove from favorites" : "Add to favorites", icon: <Star />, onSelect: () => void attempt(call("favorite_set", { favorite: fav, on: !isFav })).then(loadProfiles) }] : []),
    ...(o.kind === "materializedView" ? [{ label: "Refresh data…", icon: <RefreshCw />, separated: true, disabled: ro, onSelect: () => void previewChanges([{ op: "refreshView", schema: o.schema, name: o.name }], { ...at, title: `Refresh ${o.name}`, done: "Refreshed" }) }] : []),
    ...(o.kind === "view" || o.kind === "materializedView"
      ? [{ label: "Edit view…", icon: <Pencil />, separated: o.kind === "view", disabled: ro, onSelect: () => void newView({ ...at, schema: o.schema, view: o }) }]
      : []),
    ...(isTable
      ? [
          {
            label: "Rename…",
            icon: <Pencil />,
            separated: true,
            disabled: ro,
            onSelect: () => void prompt({ title: `Rename ${o.name}`, label: "New name", value: o.name, action: "Preview" }).then((to) => (to && to !== o.name ? previewChanges([{ op: "renameTable", ...table, to }], { ...at, title: `Rename ${o.name}`, done: "Renamed" }) : false)),
          },
          ...(cap.comments ? [{ label: "Comment…", disabled: ro, onSelect: () => void meta.table(id, database, o.schema, o.name).then((t) => prompt({ title: `Comment on ${o.name}`, label: "Comment", value: t.comment ?? "", action: "Preview", optional: true })).then((text) => (text !== undefined ? previewChanges([{ op: "comment", ...table, column: null, text: text || null }], { ...at, title: "Change comment" }) : false)) }] : []),
          { label: "Delete all rows…", icon: <Eraser />, danger: true, disabled: ro, onSelect: () => void previewChanges([{ op: "truncateTable", ...table, cascade: false }], { ...at, title: `Delete all rows of ${o.name}`, type: o.name, done: "All rows deleted" }) },
        ]
      : []),
    ...(["table", "view", "materializedView", "sequence", "index", "function", "procedure", "trigger", "type", "extension"].includes(o.kind)
      ? [
          {
            label: `Drop ${KINDS[o.kind].one.toLowerCase()}…`,
            icon: <Trash2 />,
            danger: true,
            separated: !isTable,
            disabled: ro,
            onSelect: () =>
              void previewChanges([{ op: "dropObject", kind: o.kind, schema: o.schema, name: o.name, cascade: false, table: ["trigger", "index"].includes(o.kind) ? o.detail : null, arguments: ["function", "procedure"].includes(o.kind) ? o.detail : null }], {
                ...at,
                title: `Drop ${o.name}`,
                type: rows ? o.name : undefined,
                done: `${o.name} dropped`,
              }),
          },
        ]
      : []),
  ];
}
