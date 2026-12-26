import type { ColumnDef, Engine } from "./types";
import { isMysql } from "./sql";

const TYPES: Record<string, string[]> = {
  postgres: ["bigint", "integer", "smallint", "numeric(12,2)", "double precision", "real", "text", "varchar(255)", "boolean", "date", "timestamptz", "timestamp", "time", "interval", "uuid", "jsonb", "json", "bytea", "text[]", "integer[]", "inet"],
  mysql: ["bigint", "int", "smallint", "tinyint(1)", "decimal(12,2)", "double", "float", "varchar(255)", "char(36)", "text", "longtext", "date", "datetime", "timestamp", "time", "json", "blob", "enum('a','b')", "binary(16)"],
  sqlite: ["INTEGER", "TEXT", "REAL", "NUMERIC", "BLOB"],
};
export const usualTypes = (e: Engine) => TYPES[isMysql(e) ? "mysql" : e] ?? [];
export const emptyColumn = (e: Engine): ColumnDef => ({ name: "", typeName: e === "sqlite" ? "TEXT" : e === "postgres" ? "text" : "varchar(255)", category: null, nullable: true, default: null, identity: null, generated: null, comment: null, enumValues: null });
/** Numbers that count up by themselves */
export const autoIdentity = (e: Engine) => (e === "postgres" ? "by default" : isMysql(e) ? "auto_increment" : null);
export const ACTIONS = ["NO ACTION", "RESTRICT", "CASCADE", "SET NULL", "SET DEFAULT"];
export const METHODS: Partial<Record<Engine, string[]>> = { postgres: ["btree", "hash", "gin", "gist", "brin", "spgist"], mysql: ["btree", "hash"], mariadb: ["btree", "hash"] };
