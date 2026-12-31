import { describe, expect, it } from "vitest";
import type { AutoActive, AutoStatusView } from "../src/api/types";
import { phaseLabel, restedCount, taskPhases } from "../src/lib/taskPhase";

const act = (task_id: number, state: AutoActive["state"]): AutoActive => ({ task_id, title: "t", agent: "dev", state, chat_id: null });
const auto = (active: AutoActive[]) => ({ active }) as AutoStatusView;

describe("任務實際的狀態", () => {
  it("處理中的依對話顯示；沒有資料、執行中與不認得的為處理中；其他狀態不受影響", () => {
    expect(["idle", "review", "failed", "stuck", "waiting", "queued", "quota"].map((p) => phaseLabel("claimed", p).text)).toEqual(["閒置", "待審查", "回合失敗", "卡住", "等你回答", "已排入", "等配額重置"]);
    expect([undefined, "running", "session", "toString"].map((p) => phaseLabel("claimed", p).text)).toEqual(["處理中", "處理中", "處理中", "處理中"]);
    expect(["done", "queued"].map((s) => phaseLabel(s, "idle").text)).toEqual(["完成", "佇列中"]);
  });
  it("各台分開；core 沒列出的 Thread 任務看 Thread，主對話與已封存的不算", () => {
    const m = taskPhases(
      [{ host: null, data: auto([act(1, "idle")]) }, { host: "nas", data: auto([act(1, "running")]) }, { host: "off", data: null }],
      [
        { task_id: 1, parent: "p", state: "running" },
        { task_id: 2, parent: "p", state: "review" },
        { task_id: 3, parent: null, state: "idle" },
        { task_id: 4, parent: "p", state: "closed" },
        { task_id: 2, parent: "p", state: "idle", host: "nas" },
      ],
    );
    expect(Object.fromEntries(m)).toEqual({ "1": "idle", "nas/1": "running", "2": "review", "nas/2": "idle" });
  });
  it("停下的數量", () => {
    expect(restedCount(auto([act(1, "idle"), act(2, "review"), act(3, "failed"), act(4, "stuck"), act(5, "running"), act(6, "waiting"), act(7, "quota"), act(8, "queued"), act(9, "session")]))).toBe(4);
    expect(restedCount({})).toBe(0);
  });
});
