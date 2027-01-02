import { describe, expect, it } from "vitest";
import type { ApprovalView } from "../src/api/types";
import { actionHint, actionLabel, approvalRisk, approvalTask, chatApprovals, listedApprovals, noticeCancelable, noticeStale, withParent, yours } from "../src/lib/approvals";

describe("核准的動作名稱", () => {
  it("core 的固定名稱 → 中文", () => {
    const cases: [string, string][] = [
      ["push ci", "Push"],
      ["approve", "核准 MR"],
      ["related mrs", "相關 MR"],
      ["claim", "接手任務"],
      ["transfer", "轉移任務"],
      ["read mr", "讀取範圍外的 MR"],
      ["package", "套件申請"],
      ["forward", "轉送申請"],
      ["setting", "設定變更"],
      ["learn", "學習模式申請"],
      ["lesson", "自我檢討"],
      ["tidy lessons", "整理檢討"],
      ["auto untrusted", "不受信任的任務交給 Auto"],
      ["ask", "Agent 的提問"],
    ];
    for (const [a, l] of cases) expect(actionLabel(a), a).toBe(l);
  });

  it("GitLab 操作 (core 的 `gitlab <op>`、`review <action>`)：中文名稱；對外寫入至少中風險", () => {
    const cases: [string, string, string][] = [
      ["gitlab create_mr", "開 MR", "medium"],
      ["github create_mr", "開 PR", "medium"],
      ["github clone", "Clone 專案", "low"],
      ["gitlab mr_update", "修改 MR", "medium"],
      ["gitlab pipeline", "執行 pipeline", "medium"],
      ["gitlab issue_update", "修改 Issue", "medium"],
      ["label", "改 label", "medium"],
      ["gitlab comment", "GitLab 留言", "medium"],
      ["comment", "GitLab 留言", "medium"],
      ["gitlab clone", "Clone 專案", "low"],
      ["review approve", "核准 MR", "high"],
      ["gitlab merge", "合併 MR", "high"],
      ["review unapprove", "撤回核准 MR", "high"],
    ];
    for (const [a, l, r] of cases) {
      expect(actionLabel(a), a).toBe(l);
      expect(approvalRisk(a).risk, a).toBe(r);
    }
  });

  it("不認得的照原樣 (含大小寫不同、前後空白、原型鏈的名稱)", () => {
    for (const a of ["push", "Push CI", " approve", "approve ", "改 CI 的 push", "", "toString", "__proto__", "constructor", "hasOwnProperty"]) expect(actionLabel(a), a).toBe(a);
  });

  it("較長的說明：不認得的動作沒有", () => {
    expect(actionHint("push ci")).toMatch(/^這些情況會先問你：改到 CI、第一次推送/);
    expect(actionHint("ask")).toBe("核准代表同意，拒絕代表不同意。");
    expect(actionHint("Ask")).toBeUndefined();
    expect(actionHint("approve")).toBeUndefined();
    expect(actionHint("toString")).toBeUndefined();
  });

  it("任務 0 (沒有任務) 不顯示", () => {
    expect(approvalTask(0)).toBeNull();
    expect(approvalTask(-1)).toBeNull();
    expect(approvalTask(1.5)).toBeNull();
    expect(approvalTask(Number.NaN)).toBeNull();
    expect(approvalTask(12)).toBe(12);
  });
});

describe("主對話代核准的通知", () => {
  const n = { id: 1, created: "2026-01-01T00:00:00Z", agent: "dev", kind: "parent", text: "x", approval_id: 3, approval_status: "pending" };
  const at = (s: number) => Date.parse(n.created) + s * 1000;
  const both = (x: typeof n | Omit<typeof n, "approval_id">, s: number) => [noticeCancelable(x, at(s)), noticeStale(x, at(s))];
  it("30 秒內可取消；過了仍待核准時改為留給使用者", () => {
    expect(both(n, 5)).toEqual([true, false]);
    expect(both(n, 90)).toEqual([false, true]);
  });
  it("core 給了生效時間時以它為準，不看文字；null 為不會自動生效", () => {
    const due = (due_ms: number | null, text = "lead approved approval 3 (package): x — runs in 10 s unless you cancel") => ({ ...n, text, due_ms });
    // 摘要太長，文字的結尾被切掉
    expect(both(due(at(300), "lead approved approval 3 (gitlab comment): 長"), 200)).toEqual([true, false]);
    expect(both(due(at(300)), 329)).toEqual([true, false]);
    expect(both(due(at(300)), 331)).toEqual([false, true]);
    expect(both(due(null), 1)).toEqual([false, true]);
  });
  it("已決定的、沒有核准的、其他類別兩者都不顯示", () => {
    const { approval_id: _, ...none } = n;
    for (const x of [{ ...n, approval_status: "approved" }, none, { ...n, kind: "grant" }]) for (const s of [5, 90]) expect(both(x, s)).toEqual([false, false]);
  });
});

describe("主對話決定中的核准", () => {
  const a = (id: number, chat: string, with_parent?: boolean, status = "pending"): ApprovalView => ({ id, action: "gitlab comment", agent: "dev", task_id: 0, summary: "x", status, created: "", expires: "", chat, with_parent });
  const list = [a(1, "t1", true), a(2, "t1"), a(12, "t2", true), a(4, "t1", true, "approved")];
  const ids = (l: readonly ApprovalView[]) => l.map((x) => x.id);
  it("不算你的；核准頁只有指名編號時列出 (部分相符的不算)；只在請求它的對話說明", () => {
    expect(ids(yours(list))).toEqual([2]);
    expect(ids(chatApprovals(list, "dev"))).toEqual([2]);
    expect(ids(listedApprovals(list, ""))).toEqual([2]);
    expect(ids(listedApprovals(list, "#1"))).toEqual([1, 2]);
    expect(ids(listedApprovals(list, "dev"))).toEqual([2]);
    expect(ids(withParent(list, "t1"))).toEqual([1]);
    expect(ids(withParent(null, "t1"))).toEqual([]);
  });
});
