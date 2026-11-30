import type { CellTypeCode, ColumnInfo, DbKind } from "../api/types";
import { columnToken } from "./FilterBar";

const pgTypes = new Map([
  ["int2", "smallint"], ["int4", "integer"], ["int8", "bigint"],
  ["text", "text"], ["varchar", "character varying"], ["uuid", "uuid"],
]);
const pgIntegerBits = new Map([["int2", 16], ["int4", 32], ["int8", 64]]);
const mysqlIntegerBits = new Map([["tinyint", 8], ["smallint", 16], ["mediumint", 24], ["int", 32], ["bigint", 64]]);
const mysqlStrings = new Set(["char", "varchar", "tinytext", "text", "mediumtext", "longtext"]);
const canonicalUuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

function fitsInteger(value: string, bits: number, unsigned: boolean): boolean {
  if (value.length > 20 || !/^(?:0|-?[1-9][0-9]*)$/.test(value)) return false;
  const n = BigInt(value);
  const limit = 1n << BigInt(unsigned ? bits : bits - 1);
  return n >= (unsigned ? 0n : -limit) && n < limit;
}

type LiteralKind = "integer" | "text" | "uuid";

function nativeLiteral(kind: "postgres" | "mysql", column: ColumnInfo, value: string): LiteralKind | null {
  const { dataType, castType, fullType } = column;
  if (kind === "postgres") {
    // format_type qualifies a built-in shadowed on search_path, using its catalog name.
    const builtin = pgTypes.get(dataType);
    if (!builtin || (castType !== builtin && castType !== `pg_catalog.${dataType}`)) return null;
    if (dataType === "text" || dataType === "varchar") return "text";
  } else if (mysqlStrings.has(dataType)) {
    return "text";
  }
  if (dataType === "uuid") return canonicalUuid.test(value) ? "uuid" : null;
  const bits = (kind === "postgres" ? pgIntegerBits : mysqlIntegerBits).get(dataType);
  return bits && fitsInteger(value, bits, kind === "mysql" && /\bunsigned\b/i.test(fullType)) ? "integer" : null;
}

/** Builds an equality filter only when both the fetched cell and parent comparison are lossless. */
export function foreignKeyFilter(
  kind: DbKind, sourceColumn: ColumnInfo, targetColumn: ColumnInfo, value: string | null,
  storageType?: CellTypeCode | null,
): string | null {
  // The filter is edited in a single-line input. A replacement character can mask invalid source bytes.
  if (value === null || !targetColumn.name || /[\r\n\0]/.test(value) || /[\r\n\0]/.test(targetColumn.name)) return null;
  if (kind !== "postgres" && value.includes("�")) return null;

  let literal: LiteralKind | null = null;
  if (kind === "sqlite") {
    const affinity = targetColumn.castType;
    if (storageType === "i" && ["integer", "numeric", "blob", "text"].includes(affinity) && fitsInteger(value, 64, false)) {
      literal = "integer";
    } else if (storageType === "t" && ["text", "blob"].includes(affinity)) {
      literal = "text";
    }
  } else if (kind === "postgres" || kind === "mysql") {
    literal = nativeLiteral(kind, sourceColumn, value);
    if (literal !== nativeLiteral(kind, targetColumn, value)) return null;
    if (kind === "mysql" && storageType !== (literal === "integer" ? "i" : "t")) return null;
  }
  if (!literal) return null;
  const token = literal === "integer" ? value : `'${value.replace(/'/g, "''")}'`;
  return `${columnToken(targetColumn.name)} = ${token}`;
}
