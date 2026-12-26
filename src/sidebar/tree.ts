import { create } from "zustand";
import { toAppError } from "@/lib/api";
import * as meta from "@/lib/meta";
import { hasRows, isMysql, KINDS } from "@/lib/sql";
import type { AppError, CollectionInfo, ObjectInfo, ObjectKind } from "@/lib/types";
import { call } from "@/lib/api";
import { engineOf, sqlInfo, useApp, type Session } from "@/store";

export type Icon = "connection" | "database" | "schema" | "folder" | ObjectKind | "column" | "key" | "link" | "check" | "collection";
export interface Node {
  key: string;
  label: string;
  detail?: string;
  title?: string;
  icon: Icon;
  /** Connection it belongs to */
  id: string;
  database: string;
  schema: string;
  object?: ObjectInfo;
  children?: () => Promise<Node[]>;
  /** For context menus */
  role: "connection" | "database" | "schema" | "folder" | "object" | "part" | "redisDb" | "mongoDb" | "collection";
  kind?: ObjectKind;
}

interface TreeState {
  open: Set<string>;
  children: Record<string, Node[] | AppError | "loading">;
  system: boolean;
}
export const useTree = create<TreeState>()(() => ({ open: new Set(), children: {}, system: false }));
const { getState: get, setState: set } = useTree;

export async function load(n: Node) {
  if (!n.children || get().children[n.key] === "loading") return;
  // Earlier children stay visible while they are read again.
  if (!Array.isArray(get().children[n.key])) set((s) => ({ children: { ...s.children, [n.key]: "loading" } }));
  let r: Node[] | AppError;
  try {
    r = await n.children();
  } catch (e) {
    r = toAppError(e);
  }
  set((s) => ({ children: { ...s.children, [n.key]: r } }));
}
export function toggle(n: Node, on = !get().open.has(n.key)) {
  set((s) => {
    const open = new Set(s.open);
    if (on) open.add(n.key);
    else open.delete(n.key);
    return { open };
  });
  if (on) {
    const have = get().children[n.key];
    if (have === undefined || !Array.isArray(have)) void load(n);
  }
}
/** Reads every open branch of a connection again. */
export function reload(root: Node) {
  const walk = async (n: Node) => {
    if (!get().open.has(n.key)) {
      // Closed branches are read when they are opened.
      set((s) => ({ children: Object.fromEntries(Object.entries(s.children).filter(([k]) => k !== n.key)) }));
      return;
    }
    await load(n);
    const c = get().children[n.key];
    if (Array.isArray(c)) await Promise.all(c.filter((x) => x.children).map(walk));
  };
  void walk(root);
}

export function connectionNode(s: Session): Node {
  const id = s.profile.id;
  const base = { id, database: "", schema: "" };
  const root = { ...base, key: id, label: s.profile.name, icon: "connection" as const, role: "connection" as const };
  if (s.info.kind === "redis") {
    const info = s.info;
    const sizes = new Map(info.keyspace);
    // A cluster has only one. Databases above those in use are reachable from the workspace.
    const n = info.mode === "cluster" ? 1 : Math.min(info.databases ?? 16, 64);
    return {
      ...root,
      children: async () => Array.from({ length: n }, (_, i) => ({ ...base, key: `${id}/${i}`, label: `db${i}`, detail: sizes.has(i) ? `${sizes.get(i)} keys` : undefined, icon: "database", role: "redisDb", database: String(i) })),
    };
  }
  if (s.info.kind === "mongodb")
    return {
      ...root,
      children: async () =>
        (await call<{ name: string }[]>("mongo_databases", { id })).map((d) => ({
          ...base,
          key: `${id}/${d.name}`,
          label: d.name,
          icon: "database",
          role: "mongoDb",
          database: d.name,
          children: async () => (await call<CollectionInfo[]>("mongo_collections", { id, db: d.name })).map((c) => ({ ...base, key: `${id}/${d.name}/${c.name}`, label: c.name, detail: c.kind === "collection" ? undefined : c.kind, icon: "collection", role: "collection", database: d.name, schema: c.name })),
        })),
    };
  const cap = s.info.capabilities;
  if (cap.databases)
    return {
      ...root,
      children: async () => (await meta.databases(id)).map((d) => ({ ...base, key: `${id}/${d}`, label: d, icon: "database", role: "database", database: d, children: () => schemaNodes(id, d, `${id}/${d}`) })),
    };
  return { ...root, children: () => (cap.schemas ? schemaNodes(id, "", id) : kindNodes(id, "", "main", id)) };
}

async function schemaNodes(id: string, database: string, parent: string): Promise<Node[]> {
  const mysql = isMysql(engineOf(useApp.getState().sessions[id])!);
  const list = await meta.schemas(id, database);
  return list
    .filter((s) => get().system || !s.system)
    .map((s) => ({ id, database, schema: s.name, key: `${parent}/s:${s.name}`, label: s.name, icon: mysql ? "database" : "schema", role: "schema", title: s.owner ? `Owner: ${s.owner}` : undefined, children: () => kindNodes(id, database, s.name, `${parent}/s:${s.name}`) }));
}

async function kindNodes(id: string, database: string, schema: string, parent: string): Promise<Node[]> {
  const cap = sqlInfo(useApp.getState().sessions[id])?.capabilities;
  return (cap?.objectKinds ?? []).map((kind) => ({
    id, database, schema, kind,
    key: `${parent}/k:${kind}`,
    label: KINDS[kind].many,
    icon: "folder",
    role: "folder",
    children: async () => (await meta.objects(id, database, schema, kind)).map((o) => objectNode(id, database, o, `${parent}/k:${kind}`)),
  }));
}

export function objectNode(id: string, database: string, o: ObjectInfo, parent: string): Node {
  const key = `${parent}/${o.name}${o.id ? `#${o.id}` : ""}`;
  return {
    id, database, schema: o.schema, key, label: o.name, icon: o.kind, role: "object", object: o, kind: o.kind,
    detail: o.kind === "table" ? undefined : (o.detail ?? undefined),
    children: hasRows(o.kind) ? () => partNodes(id, database, o, key) : undefined,
  };
}

async function partNodes(id: string, database: string, o: ObjectInfo, parent: string): Promise<Node[]> {
  const t = await meta.table(id, database, o.schema, o.name);
  const base = { id, database, schema: o.schema, object: o, role: "part" as const };
  const pk = new Set(t.primaryKey?.columns);
  const fk = new Set(t.foreignKeys.flatMap((f) => f.columns));
  const folder = (name: string, items: Node[]): Node[] => (items.length ? [{ ...base, key: `${parent}/${name}`, label: name, detail: String(items.length), icon: "folder", children: async () => items }] : []);
  const cols = (l: string[]) => l.join(", ");
  return [
    ...t.columns.map((c): Node => ({ ...base, key: `${parent}/c:${c.name}`, label: c.name, detail: `${c.typeName}${c.nullable ? "" : ", required"}`, title: c.comment ?? undefined, icon: pk.has(c.name) ? "key" : fk.has(c.name) ? "link" : "column" })),
    ...folder("Constraints", [
      ...(t.primaryKey ? [{ ...base, key: `${parent}/pk`, label: t.primaryKey.name ?? "Primary key", detail: cols(t.primaryKey.columns), icon: "key" as const }] : []),
      ...t.uniques.map((u, i) => ({ ...base, key: `${parent}/u:${i}`, label: u.name ?? "Unique", detail: `unique ${cols(u.columns)}`, icon: "key" as const })),
      ...t.foreignKeys.map((f, i) => ({ ...base, key: `${parent}/f:${i}`, label: f.name ?? "Foreign key", detail: `${cols(f.columns)} → ${f.refTable}`, icon: "link" as const })),
      ...t.checks.map((c, i) => ({ ...base, key: `${parent}/x:${i}`, label: c.name ?? "Check", detail: c.expression, icon: "check" as const })),
      ...t.otherConstraints.map((c, i) => ({ ...base, key: `${parent}/o:${i}`, label: c.name, detail: c.definition, icon: "check" as const })),
    ]),
    ...folder("Indexes", t.indexes.map((i) => ({ ...base, key: `${parent}/i:${i.name}`, label: i.name, detail: `${i.unique ? "unique " : ""}${cols(i.columns)}`, title: i.definition, icon: "index" as const }))),
    ...folder("Triggers", t.triggers.map((g) => ({ ...base, key: `${parent}/t:${g.name}`, label: g.name, title: g.definition, icon: "trigger" as const }))),
  ];
}
