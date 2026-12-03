import { describe, expect, it } from "vitest";
import { selectKey, typeAhead } from "../src/lib/select";

const closed = { open: false, active: 0, selected: 1, count: 3 };
const opened = { ...closed, open: true, active: 1 };
const labels = ["auto", "podman", "docker"];

describe("selectKey (APG select-only combobox)", () => {
  it("收合時：上下鍵、Enter、空白展開並反白目前的值；Home/End 到頭尾", () => {
    for (const k of ["ArrowDown", "ArrowUp", "Enter", " "]) expect(selectKey(closed, k)).toEqual({ kind: "open", active: 1 });
    expect(selectKey(closed, "Home")).toEqual({ kind: "open", active: 0 });
    expect(selectKey(closed, "End")).toEqual({ kind: "open", active: 2 });
    // 目前的值不在選項中：從第一個開始
    expect(selectKey({ ...closed, selected: -1 }, "ArrowDown")).toEqual({ kind: "open", active: 0 });
    expect(selectKey(closed, "Escape")).toEqual({ kind: "none" });
    expect(selectKey(closed, "Tab")).toEqual({ kind: "none" });
  });

  it("展開時：上下移動且不超出頭尾、Enter 與空白選取、Esc 關閉、Tab 選取但不攔截", () => {
    expect(selectKey(opened, "ArrowDown")).toEqual({ kind: "move", active: 2 });
    expect(selectKey({ ...opened, active: 2 }, "ArrowDown")).toEqual({ kind: "move", active: 2 });
    expect(selectKey(opened, "ArrowUp")).toEqual({ kind: "move", active: 0 });
    expect(selectKey({ ...opened, active: 0 }, "ArrowUp")).toEqual({ kind: "move", active: 0 });
    expect(selectKey(opened, "Home")).toEqual({ kind: "move", active: 0 });
    expect(selectKey(opened, "End")).toEqual({ kind: "move", active: 2 });
    expect(selectKey(opened, "PageDown")).toEqual({ kind: "move", active: 2 });
    expect(selectKey(opened, "PageUp")).toEqual({ kind: "move", active: 0 });
    expect(selectKey(opened, "Enter")).toEqual({ kind: "pick", index: 1, prevent: true });
    expect(selectKey(opened, " ")).toEqual({ kind: "pick", index: 1, prevent: true });
    expect(selectKey(opened, "Tab")).toEqual({ kind: "pick", index: 1, prevent: false });
    expect(selectKey(opened, "Escape")).toEqual({ kind: "close" });
  });

  it("字首跳躍 (不分大小寫、循環)", () => {
    expect(selectKey(closed, "d", labels)).toEqual({ kind: "open", active: 2 });
    expect(selectKey(opened, "A", labels)).toEqual({ kind: "move", active: 0 });
    expect(selectKey(opened, "z", labels)).toEqual({ kind: "none" });
    expect(typeAhead(["a1", "b", "a2"], 0, "a")).toBe(2);
    expect(typeAhead(["a1", "b", "a2"], 2, "a")).toBe(0);
  });

  it("沒有選項時不處理", () => {
    expect(selectKey({ open: false, active: 0, selected: -1, count: 0 }, "ArrowDown")).toEqual({ kind: "none" });
  });
});
