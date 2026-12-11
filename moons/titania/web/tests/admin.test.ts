import { describe, expect, it } from "vitest";
import { FORMS, HELP, rowsOf } from "../src/lib/settings";
import { notifyText, shouldNotify, titleFor } from "../src/lib/notify";
import { checkAgentName, checkEventName, domainOfHost } from "../src/pages/Audit";
import { autoOn, checkAutoMinutes, todosOf } from "../src/pages/Agents";
import { todoLabel } from "../src/lib/labels";
import { pendingText } from "../src/lib/alerts";
import { checkLearnMinutes } from "../src/pages/Settings";
import { originLinks, safeLink } from "../src/pages/Tasks";

describe("設定說明", () => {
  it("每個設定列都有說明，使用統計在 Claude Code 分組", () => {
    for (const g of Object.values(FORMS)) for (const r of rowsOf(g)) expect(HELP[r.key], r.key).toBeTruthy();
    const group = FORMS.agent.find((g) => g.rows.some((r) => r.key === "agent.telemetry"));
    expect(group?.title).toBe("Claude Code");
    expect(group?.rows[0]?.label).toBe("傳送使用統計");
    expect(FORMS.agent.find((g) => g.title === "建置")?.rows.some((r) => r.key === "agent.telemetry")).toBe(false);
  });
});

describe("待核准提醒", () => {
  it("分頁標題與通知只有筆數", () => {
    expect(titleFor(0)).toBe("uran");
    expect(titleFor(1)).toBe("(1) uran");
    expect(titleFor(120)).toBe("(99+) uran");
    expect(titleFor(0, "核准")).toBe("核准 · uran");
    expect(titleFor(3, "任務")).toBe("(3) 任務 · uran");
  });

  it("通知只在筆數增加時 (第一次讀到的不算)", () => {
    expect(shouldNotify(null, 3)).toBe(false);
    expect(shouldNotify(2, 3)).toBe(true);
    expect(shouldNotify(3, 3)).toBe(false);
    expect(shouldNotify(3, 1)).toBe(false);
    expect(notifyText(3)).toBe("3 筆待核准");
  });
});

describe("輸入檢查", () => {
  it("分鐘數", () => {
    for (const ok of ["1", "30", "1440"]) expect(checkAutoMinutes(ok)).toBeNull();
    for (const bad of ["0", "1441", "", "3.5", "-1", " 30", "1e3", "０"]) expect(checkAutoMinutes(bad)).not.toBeNull();
    expect(checkLearnMinutes("60")).toBeNull();
    for (const bad of ["0", "61", "", "100"]) expect(checkLearnMinutes(bad)).not.toBeNull();
  });

  it("事件與 agent 篩選", () => {
    expect(checkEventName("")).toBeNull();
    expect(checkEventName("web_login")).toBeNull();
    for (const bad of ["Web_Login", "web-login", "web login", "a".repeat(65)]) expect(checkEventName(bad)).not.toBeNull();
    expect(checkAgentName("")).toBeNull();
    expect(checkAgentName("auto-1")).toBeNull();
    for (const bad of ["Main", "1main", "../x", "--json", "a".repeat(33)]) expect(checkAgentName(bad)).not.toBeNull();
  });

  it("網站紀錄的 host 只去掉 port", () => {
    expect(domainOfHost("github.com:443")).toBe("github.com");
    expect(domainOfHost("github.com")).toBe("github.com");
    expect(domainOfHost("[::1]:443")).toBe("[::1]");
    expect(domainOfHost("a.com:443:80")).toBe("a.com:443");
  });

  it("只開 https 的 GitLab 連結", () => {
    expect(safeLink("https://gitlab.example.com/g/p/-/merge_requests/3")).toBe("https://gitlab.example.com/g/p/-/merge_requests/3");
    for (const bad of ["javascript:alert(1)", "http://gitlab.example.com/x", "https://u@evil.test/x", "//evil.test/x", "https://gitlab.example.com", "https://a b/x", null]) {
      expect(safeLink(bad)).toBeNull();
    }
  });

  it("任務來源的外部連結：MR、Issue、Repo；不安全的網址與手動任務沒有連結", () => {
    const mr = "https://gitlab.example.com/g/p/-/merge_requests/3";
    const repo = "https://gitlab.example.com/g/p";
    expect(originLinks({ events: [], url: mr, kind: "mr", iid: 3, repo_url: repo })).toEqual([
      { label: "MR !3", href: mr },
      { label: "Repo", href: repo },
    ]);
    expect(originLinks({ events: [], url: mr, kind: "issue", iid: 5, repo_url: null })).toEqual([{ label: "Issue #5", href: mr }]);
    expect(originLinks({ events: [], url: repo, kind: "repo", iid: null, repo_url: null })).toEqual([{ label: "Repo", href: repo }]);
    // 舊版 core：只有 url
    expect(originLinks({ events: [], url: mr })).toEqual([{ label: "GitLab", href: mr }]);
    expect(originLinks({ events: [], url: "javascript:alert(1)", kind: "mr", iid: 1, repo_url: "http://x/y" })).toEqual([]);
    expect(originLinks({ events: [], url: null, kind: "manual", iid: null, repo_url: null })).toEqual([]);
    expect(originLinks(null)).toEqual([]);
  });

  it("待處理項目", () => {
    expect(pendingText({ kind: "proposals", count: 2 })).toEqual({ text: "2 個設定變更待確認", to: "#/settings/general" });
    expect(pendingText({ kind: "network_disallowed", count: 1 }).to).toBe("#/settings/network");
  });

  it("agent 的待辦：只取自己的，進行中在前、同狀態依 id", () => {
    const t = (agent: string, todo_id: number, status: string) => ({ agent, todo_id, text: "", status, task_id: null, updated: "" });
    const data = {
      todos: [t("main", 5, "open"), t("other", 1, "doing"), t("main", 9, "doing"), t("main", 2, "open"), t("main", 7, "doing")],
    };
    expect(todosOf(data, "main").map((x) => x.todo_id)).toEqual([7, 9, 2, 5]);
    expect(todosOf(data, "nobody")).toEqual([]);
    expect(todosOf(null, "main")).toEqual([]);
    expect(autoOn({ auto_until_ms: null }, 1000)).toBe(false);
    expect(autoOn({ auto_until_ms: 1000 }, 1000)).toBe(false);
    expect(autoOn({ auto_until_ms: 1001 }, 1000)).toBe(true);
    expect(todoLabel("doing").text).toBe("進行中");
    expect(todoLabel("open").text).toBe("待辦");
    expect(todoLabel("done‮").text).toBe("done�");
  });

  it("待處理項目：未知種類以清洗後的原文顯示", () => {
    expect(pendingText({ kind: "x\u202ey", count: 1 }).text).toBe("x�y");
  });
});
