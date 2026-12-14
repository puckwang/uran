import { describe, expect, it } from "vitest";
import type { AgentView } from "../src/api/types";
import { addedCoordinates, coordinateOptions } from "../src/lib/coordinate";

const agent = (name: string, configured = true) => ({ name, configured }) as unknown as AgentView;

describe("指揮 (coordinates)", () => {
  it("選項：設定中的其他 Agent，依名稱排序，不含自己與已移除的", () => {
    expect(coordinateOptions([agent("b"), agent("self"), agent("a"), agent("old", false)], "self")).toEqual(["a", "b"]);
  });
  it("新增的才需要確認，移除與順序不同不算", () => {
    expect(addedCoordinates(["a", "b"], ["b", "c", "a"])).toEqual(["c"]);
    expect(addedCoordinates(["a", "b"], ["a"])).toEqual([]);
    expect(addedCoordinates([], [])).toEqual([]);
  });
});
