import { beforeEach, describe, expect, it } from "vitest";
import { historyMoves, parseRoute, samePage } from "../src/lib/router";
import { cancelLeave, confirmLeave, discardUnsaved, dropSecrets, holdLeave, setSecret, setUnsaved, takeDiscarded, unsavedCount } from "../src/lib/unsaved";

describe("未儲存的修改", () => {
  beforeEach(discardUnsaved);

  it("加總各編輯元件的項數，取消登記或放棄後不再擋換頁", () => {
    expect(holdLeave("#/tasks", () => {})).toBe(false);
    const a = Symbol();
    const off = setUnsaved(a, 2);
    setUnsaved(Symbol(), 1);
    expect(unsavedCount()).toBe(3);
    expect(holdLeave("#/tasks", () => {})).toBe(true);
    cancelLeave();
    expect(unsavedCount()).toBe(3);
    off();
    expect(unsavedCount()).toBe(1);
    discardUnsaved();
    expect(holdLeave("#/tasks", () => {})).toBe(false);
  });

  it("session 到期：秘密類欄位清掉內容並不再算未儲存，其他修改留著", () => {
    const secret = Symbol();
    let value = "glpat-secret";
    setUnsaved(secret, 1);
    setSecret(secret, () => (value = ""));
    const dialog = setSecret(Symbol(), () => (value += "!"));
    dialog();
    setUnsaved(Symbol(), 2);
    expect(dropSecrets()).toBe(true);
    expect(value).toBe("");
    expect(unsavedCount()).toBe(2);
    expect(dropSecrets()).toBe(false);
  });

  it("確認放棄：清掉未儲存的修改並換頁；取消時不換", () => {
    let moved = 0;
    setUnsaved(Symbol(), 1);
    holdLeave("#/tasks", () => moved++);
    cancelLeave();
    expect(moved).toBe(0);
    holdLeave("#/tasks", () => moved++);
    expect(takeDiscarded()).toBe(false);
    confirmLeave();
    expect(moved).toBe(1);
    expect(unsavedCount()).toBe(0);
    // 接著的換頁重新掛載頁面 (一次)
    expect(takeDiscarded()).toBe(true);
    expect(takeDiscarded()).toBe(false);
  });

  it("瀏覽紀錄移動的筆數：只有上一頁、下一頁才算；新的紀錄與不支援的瀏覽器為 0", () => {
    expect(historyMoves(2, 1, true)).toBe(-1);
    expect(historyMoves(4, 1, true)).toBe(-3);
    expect(historyMoves(1, 2, true)).toBe(1);
    expect(historyMoves(1, 2, false)).toBe(0);
    expect(historyMoves(null, null, true)).toBe(0);
  });

  it("只有 Agent 頁換區塊算同一頁", () => {
    const same = (a: string, b: string) => samePage(parseRoute(a), parseRoute(b));
    expect(same("#/agents/main?section=run", "#/agents/main?section=claude")).toBe(true);
    expect(same("#/agents/main", "#/agents/dev")).toBe(false);
    expect(same("#/flows/1", "#/flows/1?section=versions")).toBe(true);
    for (const to of ["#/flows/2", "#/flows/run-1", "#/flows", "#/flows/new"]) expect(same("#/flows/1", to), to).toBe(false);
    expect(same("#/settings/general", "#/settings/agent")).toBe(false);
    expect(same("#/settings/claude/memory", "#/settings/claude")).toBe(false);
  });
});
