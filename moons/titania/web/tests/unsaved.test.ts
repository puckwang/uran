import { beforeEach, describe, expect, it } from "vitest";
import { parseRoute, samePage } from "../src/lib/router";
import { cancelLeave, discardUnsaved, holdLeave, setUnsaved, unsavedCount } from "../src/lib/unsaved";

describe("未儲存的修改", () => {
  beforeEach(discardUnsaved);

  it("加總各編輯元件的項數，取消登記或放棄後不再擋換頁", () => {
    expect(holdLeave("#/tasks")).toBe(false);
    const a = Symbol();
    const off = setUnsaved(a, 2);
    setUnsaved(Symbol(), 1);
    expect(unsavedCount()).toBe(3);
    expect(holdLeave("#/tasks")).toBe(true);
    cancelLeave();
    expect(unsavedCount()).toBe(3);
    off();
    expect(unsavedCount()).toBe(1);
    discardUnsaved();
    expect(holdLeave("#/tasks")).toBe(false);
  });

  it("只有 Agent 頁換區塊算同一頁", () => {
    const same = (a: string, b: string) => samePage(parseRoute(a), parseRoute(b));
    expect(same("#/agents/main?section=run", "#/agents/main?section=claude")).toBe(true);
    expect(same("#/agents/main", "#/agents/dev")).toBe(false);
    expect(same("#/settings/general", "#/settings/agent")).toBe(false);
    expect(same("#/settings/claude/memory", "#/settings/claude")).toBe(false);
  });
});
