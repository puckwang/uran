import { expect, it } from "vitest";
import mcp from "../../../miranda/src/mcp.rs?raw";
import { toolLabel } from "../src/lib/coreText";

it("miranda 的每個 tool 都有中文名稱", () => {
  const body = mcp.slice(mcp.indexOf("pub fn tools() -> Value {"));
  const names = [...body.slice(0, body.indexOf("\n}\n")).matchAll(/^ {12}"name": "([a-z_]+)",$/gm)].map((m) => m[1]!);
  expect(names.length).toBeGreaterThan(40);
  expect(names.filter((n) => toolLabel(n) === null)).toEqual([]);
});
