import { describe, expect, it } from "vitest";
import type { ColumnInfo } from "../api/types";
import { foreignKeyFilter, foreignKeySourceEligible } from "./foreignKeys";

const col = (dataType: string, fullType = dataType, castType = dataType, name = "id"): ColumnInfo => ({
  name, dataType, fullType, castType, nullable: false, default: null, isPrimaryKey: false, readOnly: false,
});
const text = col("text");
const int8 = col("int8", "bigint", "bigint");
const unsigned = col("bigint", "bigint unsigned");
const any = col("any", "ANY", "blob");

describe("foreignKeyFilter", () => {
  it("preserves integer digits through each engine's native bounds", () => {
    expect(foreignKeyFilter("mysql", unsigned, unsigned, "18446744073709551615", "i")).toBe("id = 18446744073709551615");
    expect(foreignKeyFilter("mysql", unsigned, unsigned, "18446744073709551616", "i")).toBeNull();
    expect(foreignKeyFilter("mysql", unsigned, unsigned, "-1", "i")).toBeNull();
    expect(foreignKeyFilter("postgres", int8, int8, "-9223372036854775808")).toBe("id = -9223372036854775808");
    expect(foreignKeyFilter("postgres", int8, col("int2", "smallint", "smallint"), "32768")).toBeNull();
    for (const v of ["00", "-0", "01", "+1", "1.0", "1e4", "9223372036854775808"]) {
      expect(foreignKeyFilter("postgres", int8, int8, v)).toBeNull();
    }
    expect(foreignKeyFilter("sqlite", any, any, "0", "i")).toBe("id = 0");
  });

  it("preserves strings and escapes names and literals in the filter grammar", () => {
    expect(foreignKeyFilter("postgres", text, col("text", "text", "text", "a`b"), "O'Brien")).toBe("`a``b` = 'O''Brien'");
    expect(foreignKeyFilter("mysql", text, text, "007", "t")).toBe("id = '007'");
    expect(foreignKeyFilter("sqlite", any, any, "", "t")).toBe("id = ''");
    expect(foreignKeyFilter("sqlite", any, any, "5", "i")).toBe("id = 5");
    expect(foreignKeyFilter("sqlite", any, any, "5", "t")).toBe("id = '5'");
  });

  it("rejects fixed/variable MySQL text pairs whose stored padding can differ from the grid", () => {
    const fixed = col("char", "char(3)");
    const varying = col("varchar", "varchar(3)");
    expect(foreignKeyFilter("mysql", fixed, varying, "a", "t")).toBeNull();
    expect(foreignKeyFilter("mysql", varying, fixed, "b  ", "t")).toBeNull();
    expect(foreignKeyFilter("mysql", fixed, fixed, "a", "t")).toBe("id = 'a'");
    expect(foreignKeyFilter("mysql", varying, varying, "b  ", "t")).toBe("id = 'b  '");
  });

  it("accepts a canonical PostgreSQL or MariaDB UUID", () => {
    const uuid = "463dec8d-05fd-4bf4-b3c6-d77f304216a2";
    expect(foreignKeyFilter("postgres", col("uuid"), col("uuid"), uuid)).toBe(`id = '${uuid}'`);
    expect(foreignKeyFilter("mysql", col("uuid"), col("uuid"), uuid, "t")).toBe(`id = '${uuid}'`);
    const builtin = col("uuid", "pg_catalog.uuid", "pg_catalog.uuid");
    expect(foreignKeyFilter("postgres", builtin, builtin, uuid)).toBe(`id = '${uuid}'`);
    expect(foreignKeyFilter("postgres", col("uuid", "uuid", "fx.uuid"), builtin, uuid)).toBeNull();
    expect(foreignKeyFilter("postgres", col("uuid"), col("uuid"), "invalid")).toBeNull();
    expect(foreignKeyFilter("mysql", col("uuid"), col("uuid"), "invalid", "t")).toBeNull();
  });

  it("rejects unsupported comparisons and ambiguous or unrepresentable displays", () => {
    for (const value of [null, "a\nb", "a\rb", "a\0b"]) expect(foreignKeyFilter("postgres", text, text, value)).toBeNull();
    for (const name of ["", "a\nb", "a\rb"]) expect(foreignKeyFilter("postgres", text, { ...text, name }, "x")).toBeNull();
    expect(foreignKeyFilter("sqlite", any, any, "x�", "t")).toBeNull();
    expect(foreignKeyFilter("mysql", text, text, "�", "t")).toBeNull();
    expect(foreignKeyFilter("postgres", text, text, "�")).toBe("id = '�'");
    expect(foreignKeyFilter("sqlite", any, any, "5", "r")).toBeNull();
    expect(foreignKeyFilter("sqlite", any, any, "5")).toBeNull();
    expect(foreignKeyFilter("sqlite", any, col("real"), "5", "i")).toBeNull();
    expect(foreignKeyFilter("mysql", unsigned, unsigned, "5", "b")).toBeNull();
    expect(foreignKeyFilter("postgres", int8, text, "5")).toBeNull();
    expect(foreignKeyFilter("postgres", col("numeric"), col("numeric"), "5")).toBeNull();
    expect(foreignKeyFilter("mongodb", text, text, "5", "t")).toBeNull();
  });
});


it("checks fetched source scalars before looking up the actual target affinity", () => {
  const real = col("REAL", "REAL", "real");
  expect(foreignKeySourceEligible("sqlite", real, "007", "t")).toBe(true);
  expect(foreignKeySourceEligible("sqlite", real, "1.5", "r")).toBe(false);
  expect(foreignKeySourceEligible("mysql", unsigned, "42", "t")).toBe(false);
  expect(foreignKeySourceEligible("postgres", int8, null)).toBe(false);
});
