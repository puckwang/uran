import { describe, expect, it } from "vitest";
import type { AgentView } from "../src/api/types";
import { addedTargets, coordinateOptions, farOptions, readTargets, writeTargets } from "../src/lib/coordinate";

const agent = (name: string, configured = true) => ({ name, configured }) as unknown as AgentView;

describe("指揮 (coordinates)", () => {
  it("選項：設定中的其他 Agent，依名稱排序，不含自己與已移除的", () => {
    expect(coordinateOptions([agent("b"), agent("self"), agent("a"), agent("old", false)], "self")).toEqual(["a", "b"]);
  });

  it("其他主機的選項寫成 `<主機>/<Agent>`；還沒讀到的主機沒有選項，同名的 Agent 兩台都列", () => {
    expect(farOptions([{ host: "vm", data: [agent("main"), agent("old", false)] }, { host: "lab", data: [agent("main")] }, { host: "down", data: null }, { host: null, data: [agent("here")] }])).toEqual(["lab:main", "vm:main"]);
  });

  it("「全部」只包含這台的：其他主機的另外列；讀寫來回相同", () => {
    for (const names of [[], ["*"], ["dev"], ["dev", "vm:dev"], ["*", "vm:dev"]]) {
      const { scope, picked } = readTargets(names);
      expect(writeTargets(scope, picked)).toEqual(names);
    }
    expect(writeTargets("all", ["dev", "vm:dev"])).toEqual(["*", "vm:dev"]);
    expect(writeTargets("none", ["dev", "vm:dev"])).toEqual([]);
  });

  it("多了對象才是放寬；已經是全部時，其他主機的仍然算", () => {
    expect(addedTargets(["*"], ["dev", "vm:dev"])).toEqual(["vm:dev"]);
    expect(addedTargets(["dev"], ["*"])).toEqual(["*"]);
    expect(addedTargets(["dev", "vm:dev"], ["vm:dev"])).toEqual([]);
  });
});
