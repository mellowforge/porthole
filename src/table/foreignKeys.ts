import type { CellTypeCode, ColumnInfo, DbKind } from "../api/types";
import { columnToken } from "./FilterBar";

// Numeric entries carry the native integer width in bits.
type Scalar = "text" | "fixedText" | "uuid" | number;
const pgTypes = new Map<string, { cast: string; scalar: Scalar }>([
  ["int2", { cast: "smallint", scalar: 16 }], ["int4", { cast: "integer", scalar: 32 }],
  ["int8", { cast: "bigint", scalar: 64 }], ["text", { cast: "text", scalar: "text" }],
  ["varchar", { cast: "character varying", scalar: "text" }], ["uuid", { cast: "uuid", scalar: "uuid" }],
]);
const mysqlTypes = new Map<string, Scalar>([
  ["tinyint", 8], ["smallint", 16], ["mediumint", 24], ["int", 32], ["bigint", 64],
  ["char", "fixedText"], ["varchar", "text"], ["tinytext", "text"], ["text", "text"],
  ["mediumtext", "text"], ["longtext", "text"], ["uuid", "uuid"],
]);
const canonicalUuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

function fitsInteger(value: string, bits: number, unsigned: boolean): boolean {
  if (value.length > 20 || !/^(?:0|-?[1-9][0-9]*)$/.test(value)) return false;
  const n = BigInt(value);
  const limit = 1n << BigInt(unsigned ? bits : bits - 1);
  return n >= (unsigned ? 0n : -limit) && n < limit;
}

type LiteralKind = "integer" | "text" | "fixedText" | "uuid";

function nativeLiteral(kind: "postgres" | "mysql", column: ColumnInfo, value: string): LiteralKind | null {
  const { dataType, castType, fullType } = column;
  let scalar: Scalar | undefined;
  if (kind === "postgres") {
    // format_type qualifies a built-in shadowed on search_path, using its catalog name.
    const builtin = pgTypes.get(dataType);
    if (!builtin || (castType !== builtin.cast && castType !== `pg_catalog.${dataType}`)) return null;
    scalar = builtin.scalar;
  } else {
    // CHAR projection trims padding. A NO PAD FK across fixed/variable types can compare stored spaces.
    scalar = mysqlTypes.get(dataType);
  }
  if (typeof scalar === "number") {
    return fitsInteger(value, scalar, kind === "mysql" && /\bunsigned\b/i.test(fullType)) ? "integer" : null;
  }
  if (scalar === "uuid" && !canonicalUuid.test(value)) return null;
  return scalar ?? null;
}

function sourceLiteral(
  kind: DbKind, column: ColumnInfo, value: string | null, storageType?: CellTypeCode | null,
): LiteralKind | null {
  // The single-line filter must preserve the fetched value, including every decoded character.
  if (value === null || /[\r\n\0]/.test(value) || (kind !== "postgres" && value.includes("�"))) return null;
  if (kind === "sqlite") {
    if (storageType === "i" && fitsInteger(value, 64, false)) return "integer";
    return storageType === "t" ? "text" : null;
  }
  if (kind !== "postgres" && kind !== "mysql") return null;
  const literal = nativeLiteral(kind, column, value);
  if (kind === "mysql" && storageType !== (literal === "integer" ? "i" : "t")) return null;
  return literal;
}

export function foreignKeySourceEligible(
  kind: DbKind, column: ColumnInfo, value: string | null, storageType?: CellTypeCode | null,
): boolean {
  return sourceLiteral(kind, column, value, storageType) !== null;
}

/** Checks the scalar types and fetched value of a single-column relationship candidate. */
export function foreignKeyFilter(
  kind: DbKind, sourceColumn: ColumnInfo, targetColumn: ColumnInfo, value: string | null,
  storageType?: CellTypeCode | null,
): string | null {
  if (value === null || !targetColumn.name || /[\r\n\0]/.test(targetColumn.name)) return null;
  const literal = sourceLiteral(kind, sourceColumn, value, storageType);
  if (!literal) return null;
  if (kind === "sqlite") {
    const affinities = literal === "integer" ? ["integer", "numeric", "blob", "text"] : ["text", "blob"];
    if (!affinities.includes(targetColumn.castType)) return null;
  } else if ((kind !== "postgres" && kind !== "mysql") || literal !== nativeLiteral(kind, targetColumn, value)) {
    return null;
  }
  const token = literal === "integer" ? value : `'${value.replace(/'/g, "''")}'`;
  return `${columnToken(targetColumn.name)} = ${token}`;
}
