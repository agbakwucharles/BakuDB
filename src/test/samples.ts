import type { ColumnDef, Page, TableDetail } from "@/lib/types";

export const column = (name: string, typeName = "text", more: Partial<ColumnDef> = {}): ColumnDef =>
  ({ name, typeName, nullable: true, default: null, identity: null, generated: null, comment: null, category: "text", enumValues: null, ...more }) as ColumnDef;

export const table = (name: string, columns: ColumnDef[], more: Partial<TableDetail> = {}): TableDetail => ({
  schema: "public", name, kind: "table", comment: null, owner: null, columns, primaryKey: { name: null, columns: ["id"] }, foreignKeys: [], uniques: [], checks: [], otherConstraints: [], indexes: [], triggers: [],
  definition: null, estimatedRows: null, sizeBytes: null, rowKey: { kind: "primaryKey", columns: ["id"] }, notEditable: null, extension: null, ...more,
});
export const customers = table("customers", [column("id", "bigint"), column("name"), column("full name")]);
export const orders = table("orders", [column("id", "bigint"), column("customer_id", "bigint"), column("select")], {
  foreignKeys: [{ name: "fk", columns: ["customer_id"], refSchema: "public", refTable: "customers", refColumns: ["id"], onDelete: null, onUpdate: null, definition: "" } as TableDetail["foreignKeys"][number]],
});
export const reviews = table("reviews", [column("id", "integer"), column("customer_id", "integer"), column("order_id", "text")]);

export const page: Page = {
  columns: [
    { name: "id", typeName: "bigint", category: "number" },
    { name: "name", typeName: "text", category: "text" },
    { name: "photo", typeName: "bytea", category: "binary" },
  ],
  rows: [["1", "Ann", null], ["2", null, { b: "00ff", n: 2 }], ["3", { t: "long", n: 90000 }, null]],
  keys: [["1"], ["2"], ["3"]],
  hasMore: false,
} as unknown as Page;
