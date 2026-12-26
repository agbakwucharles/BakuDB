// Names and structure of databases, read once and shared by the explorer, completion and diagrams.
import { call } from "./api";
import type { ObjectInfo, ObjectKind, SchemaInfo, TableDetail } from "./types";

const cache = new Map<string, Promise<unknown>>();
function once<T>(key: string, load: () => Promise<T>): Promise<T> {
  let p = cache.get(key) as Promise<T> | undefined;
  if (!p) {
    p = load();
    cache.set(key, p);
    // A failure is not remembered, so the next request tries again.
    p.catch(() => cache.get(key) === p && cache.delete(key));
  }
  return p;
}
const key = (...parts: string[]) => parts.join("\u0000");

export const databases = (id: string) => once(key(id, "databases"), () => call<string[]>("databases_list", { id }));
export const schemas = (id: string, database: string) => once(key(id, "schemas", database), () => call<SchemaInfo[]>("schemas_list", { id, database }));
export const objects = (id: string, database: string, schema: string, kind: ObjectKind) =>
  once(key(id, "objects", database, schema, kind), () => call<ObjectInfo[]>("objects_list", { id, database, schema, kind }));
export const table = (id: string, database: string, schema: string, name: string) =>
  once(key(id, "table", database, schema, name), () => call<TableDetail>("table_get", { id, database, schema, name }));
export const tables = (id: string, database: string, schema: string) => once(key(id, "tables", database, schema), () => call<TableDetail[]>("tables_get", { id, database, schema }));

export function forget(id: string) {
  for (const k of cache.keys()) if (k.startsWith(`${id}\u0000`)) cache.delete(k);
}
