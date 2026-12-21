import { describe, expect, it } from "vitest";
import type { ApprovalView } from "../src/api/types";
import { chatApprovals } from "../src/lib/approvals";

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
});
