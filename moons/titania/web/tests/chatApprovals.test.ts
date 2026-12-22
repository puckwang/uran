import { describe, expect, it } from "vitest";
import type { ApprovalView } from "../src/api/types";
import { chatApprovals, paneApprovals } from "../src/lib/approvals";

const ap = (id: number, agent: string, status = "pending"): ApprovalView => ({ id, action: "comment", agent, task_id: 0, summary: "s", status, created: "", expires: "" });

describe("chatApprovals", () => {
  it("只留這個 Agent 的待核准，舊的在前", () => {
    const list = [ap(5, "a"), ap(2, "a"), ap(3, "b"), ap(4, "a", "approved"), ap(1, "A")];
    expect(chatApprovals(list, "a").map((a) => a.id)).toEqual([2, 5]);
  });
  it("沒有資料時為空", () => {
    expect(chatApprovals(null, "a")).toEqual([]);
    expect(chatApprovals(undefined, "a")).toEqual([]);
  });
  it("並排的主對話與 Thread 是同一個 Agent：Thread 的任務的核准只在 Thread，其他只在主對話", () => {
    const rows = [{ ...ap(1, "a"), task_id: 7 }, ap(2, "a"), { ...ap(3, "a"), task_id: 9 }];
    const ids = (r: ApprovalView[]) => r.map((x) => x.id);
    expect(ids(paneApprovals(rows, "a", false, { agent: "a", task_id: 7 }, null))).toEqual([2, 3]);
    expect(ids(paneApprovals(rows, "a", true, { agent: "a", task_id: null }, 7))).toEqual([1]);
    // 沒有任務的 Thread：分不出來，全部在主對話
    expect(ids(paneApprovals(rows, "a", false, { agent: "a", task_id: null }, null))).toEqual([1, 2, 3]);
    expect(ids(paneApprovals(rows, "a", true, { agent: "a", task_id: null }, null))).toEqual([]);
    // 不同 Agent 或沒有並排：照舊
    expect(ids(paneApprovals(rows, "a", true, { agent: "b", task_id: null }, 7))).toEqual([1, 2, 3]);
    expect(ids(paneApprovals(rows, "a", false, null, null))).toEqual([1, 2, 3]);
  });
});
