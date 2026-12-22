// 清單、表單、回饋與無障礙的改善：任務的網址篩選與排序、失敗任務的下一步、核准的排序、白名單的萬用字元、
// 核准後的稽核連結、頁首的 live region、圖表的文字替代、widget 的上次更新

import { describe, expect, it } from "vitest";
import type { ApprovalView, TaskView } from "../src/api/types";
import { liveCounts } from "../src/components/Shell";
import { href, parseRoute, taskQuery, TASK_QUERY } from "../src/lib/router";
import { sortRows } from "../src/lib/sort";
import { stampOf } from "../src/lib/stamp";
import { canRequeueTask, nextSteps, taskValue } from "../src/lib/taskList";
import { decidedLink } from "../src/lib/useDecide";
import { approvalSorter, sortFor } from "../src/pages/Approvals";
import { histogramSummary, stripSummary, trendSummary } from "../src/pages/OverviewWidgets";
import { checkAllowDomain } from "../src/pages/Settings";

const task = (id: number, status: string, agent: string | null, created: string, result: string | null = null): TaskView => ({
  id,
  title: `t${id}`,
  body: "",
  status,
  source: "user",
  agent,
  untrusted: false,
  created,
  updated: created,
  result,
});

describe("任務的網址篩選 (#/tasks?id=&status=&q=)", () => {
  it("解析與產生：預設值不寫，id 在前", () => {
    expect(parseRoute("#/tasks")).toEqual({ page: "tasks", id: null, filter: TASK_QUERY });
    expect(parseRoute("#/tasks?id=12")).toEqual({ page: "tasks", id: 12, filter: TASK_QUERY });
    expect(parseRoute("#/tasks?status=all")).toEqual({ page: "tasks", id: null, filter: { status: "all", q: "" } });
    expect(parseRoute("#/tasks?q=%E4%BF%AE%E6%AD%A3%20bug&id=7")).toEqual({ page: "tasks", id: 7, filter: { status: "open", q: "修正 bug" } });
    expect(href({ page: "tasks", id: null, filter: TASK_QUERY })).toBe("#/tasks");
    expect(href({ page: "tasks", id: 3, filter: { status: "all", q: "a&b=c" } })).toBe("#/tasks?id=3&status=all&q=a%26b%3Dc");
    // 只有空白的關鍵字不寫
    expect(href({ page: "tasks", id: null, filter: { status: "open", q: "  " } })).toBe("#/tasks");
    // 來回一致
    const f = { status: "all" as const, q: "x/#?y" };
    expect(parseRoute(href({ page: "tasks", id: 9, filter: f }))).toEqual({ page: "tasks", id: 9, filter: f });
  });

  it("不合格時整個忽略 (清單、預設篩選)", () => {
    for (const s of [
      "status=done",
      "status=ALL",
      "status=all&status=open",
      "q=",
      "q=a&q=b",
      "id=01&status=all",
      "id=1&id=2",
      "x=1&status=all",
      "status=all&",
      "q=%E0%A4%A",
      `q=${"a".repeat(101)}`,
      "q=a=b",
      "id=%31",
    ]) {
      expect(taskQuery(s), s).toEqual({ id: null, filter: TASK_QUERY });
    }
    // 100 個字元 (以字元計，不是 UTF-16) 以內接受
    expect(taskQuery(`q=${encodeURIComponent("修".repeat(100))}`).filter?.q).toBe("修".repeat(100));
    // 每次解析都是新的 filter 物件 (無篩選時也是)：頁面以物件換了判斷網址換了，重設在頁面上改過的篩選
    for (const s of ["", "id=7", "status=all", "x=1"]) {
      const a = taskQuery(s).filter;
      expect(a).not.toBe(taskQuery(s).filter);
      expect(a).not.toBe(TASK_QUERY);
    }
    const r = parseRoute("#/tasks/7");
    expect(r.page === "tasks" && r.filter).not.toBe(TASK_QUERY);
    // 舊的路徑形式不能再帶查詢字串
    expect(parseRoute("#/tasks/12?status=all")).toEqual({ page: "overview" });
  });
});

describe("任務的排序", () => {
  const rows = [task(1, "done", "main", "2026-12-01T00:00:00Z"), task(2, "claimed", null, "2026-12-03T00:00:00Z"), task(3, "failed", "auto-1", "bad"), task(4, "queued", "main", "2026-12-02T00:00:00Z")];
  const ids = (k: Parameters<typeof taskValue>[1], dir: 1 | -1) => sortRows(rows, { key: k, dir }, taskValue).map((t) => t.id);

  it("狀態：處理中、佇列中、失敗、完成", () => {
    expect(ids("status", 1)).toEqual([2, 4, 3, 1]);
    expect(ids("status", -1)).toEqual([1, 3, 4, 2]);
  });

  it("Agent、建立時間：沒有值的排最後 (不受方向影響)", () => {
    expect(ids("agent", 1)).toEqual([3, 1, 4, 2]);
    expect(ids("agent", -1)).toEqual([1, 4, 3, 2]);
    expect(ids("created", 1)).toEqual([1, 4, 2, 3]);
    expect(ids("created", -1)).toEqual([2, 4, 1, 3]);
    expect(ids("id", -1)).toEqual([4, 3, 2, 1]);
  });
});

describe("失敗任務的下一步", () => {
  it("依失敗原因排序，沒有其他 Agent 時不交給其他 Agent", () => {
    expect(nextSteps({ status: "failed", result: "needs a human: 需要權限" }, 2)).toEqual(["log", "handoff", "requeue"]);
    expect(nextSteps({ status: "failed", result: "auto: timed out after 15 minutes without completing the task" }, 1)).toEqual(["handoff", "requeue", "log"]);
    expect(nextSteps({ status: "failed", result: "auto: lost the agent process" }, 1)).toEqual(["requeue", "handoff", "log"]);
    expect(nextSteps({ status: "failed", result: "auto: timed out after 15 minutes" }, 0)).toEqual(["requeue", "log"]);
    expect(nextSteps({ status: "cancelled", result: null }, 0)).toEqual(["requeue", "log"]);
    // 開頭不是 needs a human 的不算
    expect(nextSteps({ status: "failed", result: "x needs a human: y" }, 1)[0]).toBe("requeue");
    for (const st of ["queued", "claimed", "Failed"]) expect(nextSteps({ status: st, result: "needs a human: x" }, 3)).toEqual([]);
  });
  it("完成的任務可以重新開啟；Thread 的任務只能重新開啟 (跟著 Thread)", () => {
    expect(nextSteps({ status: "done", result: "ok" }, 2)).toEqual(["reopen"]);
    expect(nextSteps({ status: "done", result: null, chat_id: "c" }, 2)).toEqual(["reopen"]);
    for (const st of ["failed", "cancelled"]) expect(nextSteps({ status: st, result: "auto: timed out after 15 minutes", chat_id: "c" }, 3)).toEqual(["reopen", "log"]);
    expect(nextSteps({ status: "claimed", result: null, chat_id: "c" }, 3)).toEqual([]);
    expect(canRequeueTask({ status: "failed", chat_id: null })).toBe(true);
    expect(canRequeueTask({ status: "cancelled" })).toBe(true);
    expect(canRequeueTask({ status: "failed", chat_id: "c" })).toBe(false);
    expect(canRequeueTask({ status: "done", chat_id: null })).toBe(false);
  });
});

describe("核准的排序", () => {
  const ap = (id: number, agent: string, status: string, expires: string): ApprovalView =>
    ({ id, agent, status, expires, action: "push", summary: "", task_id: 0, created: "2026-12-01T00:00:00Z" }) as unknown as ApprovalView;
  const list = [ap(1, "main", "denied", "2026-12-10T03:00:00Z"), ap(2, "auto-1", "approved", "2026-12-10T01:00:00Z"), ap(3, "main", "expired", "2026-12-10T02:00:00Z"), ap(4, "auto-1", "used", "x")];
  const order = (k: Parameters<typeof approvalSorter>[0]) => [...list].sort(approvalSorter(k)).map((a) => a.id);

  it("到期、建立時間、狀態、Agent (相同時新的在前)", () => {
    expect(order("expiry")).toEqual([2, 3, 1, 4]);
    expect(order("created")).toEqual([4, 3, 2, 1]);
    expect(order("status")).toEqual([2, 1, 4, 3]);
    expect(order("agent")).toEqual([4, 2, 3, 1]);
  });

  it("換範圍時不可用的排序回到預設", () => {
    expect(sortFor("pending", null)).toBe("expiry");
    expect(sortFor("done", null)).toBe("created");
    expect(sortFor("pending", "status")).toBe("expiry");
    expect(sortFor("done", "expiry")).toBe("created");
    expect(sortFor("done", "agent")).toBe("agent");
  });

  it("toast 的稽核連結：任務事件的核准紀錄", () => {
    expect(decidedLink({ id: 12, verb: "approve" })).toEqual({ href: "#/audit/tasks?q=approval_approved%2012", label: "在稽核查看" });
    expect(decidedLink({ id: 3, verb: "deny" }).href).toBe("#/audit/tasks?q=approval_denied%203");
    expect(parseRoute(decidedLink({ id: 12, verb: "approve" }).href)).toEqual({ page: "audit", tab: "tasks", q: "approval_approved 12" });
  });
});

describe("網路白名單的萬用字元", () => {
  it("*. 開頭時說明改用含子網域；其他照網域規則", () => {
    expect(checkAllowDomain("*.example.com")).toBe("不用 *：輸入 example.com 並勾選「含子網域」(也包含 example.com 本身)");
    expect(checkAllowDomain("example.com")).toBeNull();
    expect(checkAllowDomain("a.*.example.com")).not.toBeNull();
    expect(checkAllowDomain("*example.com")).not.toBeNull();
  });
});

describe("無障礙", () => {
  it("頁首的 live region：待核准與權限詢問", () => {
    expect(liveCounts(0, 0)).toBe("");
    expect(liveCounts(3, 0)).toBe("3 筆待核准");
    expect(liveCounts(0, 1)).toBe("1 個權限詢問等待回答");
    expect(liveCounts(2, 5)).toBe("2 筆待核准，5 個權限詢問等待回答");
  });

  it("圖表的文字替代", () => {
    const trend = [
      { done: 3, failed: 1, approvals: 0 },
      { done: 0, failed: 0, approvals: 2 },
      { done: 39, failed: 1, approvals: 1 },
    ];
    expect(trendSummary(trend, "24 小時")).toBe("過去 24 小時 44 個任務：完成 42、失敗 2、核准請求 3");
    expect(trendSummary(trend)).toBe("任務趨勢：完成 42、失敗 2、核准請求 3");
    expect(trendSummary([], "1 小時")).toBe("過去 1 小時 0 個任務：完成 0、失敗 0、核准請求 0");
    expect(stripSummary("main", [0, 1, 1, 2, 3, 1, 0])).toBe("main 的活動 (共 7 格)：有活動 3、等待核准 1、tool 失敗 1");
    expect(histogramSummary("最近 24 小時的連線數", [5, 0, 7], [1, 0, 2])).toBe("最近 24 小時的連線數：共 12 筆，拒絕 3 筆");
  });

  it("widget 的上次更新：相對時間，停止更新時加「已停止」", () => {
    const at = Date.UTC(2026, 11, 10, 3, 0, 0);
    expect(stampOf(at, at + 30_000, true)).toMatchObject({ text: "剛剛", off: false });
    expect(stampOf(at, at + 5 * 60_000 + 59_000, true).text).toBe("5 分前");
    expect(stampOf(at, at + 2 * 3600_000, false)).toMatchObject({ text: "2 小時前 · 已停止", off: true });
    expect(stampOf(at, at + 1000, true).label).toMatch(/^資料更新於 \d{2}:\d{2}:\d{2}，有變化時自動更新$/);
    expect(stampOf(at, at + 1000, false).label).toMatch(/^已停止自動更新/);
    // 時鐘往回 (比到達時間早) 時不出現負數
    expect(stampOf(at, at - 5000, true).text).toBe("剛剛");
  });
});
