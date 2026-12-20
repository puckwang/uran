import rs from "../../proto/src/agents.rs?raw";
import { describe, expect, it } from "vitest";
import { BUILTIN_TOOLS } from "../src/lib/builtinTools";

describe("內建 tool 清單", () => {
  it("與 proto 的 BUILTIN_TOOLS 相同 (順序也相同)", () => {
    const body = /pub const BUILTIN_TOOLS: &\[&str\] = &\[([\s\S]*?)\];/.exec(rs)?.[1] ?? "";
    const names = [...body.matchAll(/"([^"]+)"/g)].map((m) => m[1]);
    expect(names.length).toBeGreaterThan(10);
    expect([...BUILTIN_TOOLS]).toEqual(names);
  });
});
