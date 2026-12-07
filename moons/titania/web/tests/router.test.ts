import { describe, expect, it } from "vitest";
import { href, parseRoute, type Route } from "../src/lib/router";

describe("parseRoute", () => {
  it("各頁", () => {
    expect(parseRoute("")).toEqual({ page: "overview" });
    expect(parseRoute("#/")).toEqual({ page: "overview" });
    expect(parseRoute("#/agents")).toEqual({ page: "agents" });
    expect(parseRoute("#/tasks/")).toEqual({ page: "tasks", id: null });
    expect(parseRoute("#/approvals")).toEqual({ page: "approvals" });
    // 看板併入總覽：舊的 #/board 導到總覽，任務面板一樣以 ?task= 開啟
    expect(parseRoute("#/board")).toEqual({ page: "overview" });
    expect(parseRoute("#/board?task=7")).toEqual({ page: "overview", task: 7 });
    expect(parseRoute("#/?task=7")).toEqual({ page: "overview", task: 7 });
    // 格式不對時只開總覽：0 開頭、負數、非數字、多餘參數、編碼變形
    for (const p of ["#/", "#/board"]) {
      for (const q of ["task=07", "task=-1", "task=x", "task=1&task=2", "task=%31", "id=1", `task=${"9".repeat(11)}`]) {
        expect(parseRoute(`${p}?${q}`)).toEqual({ page: "overview" });
      }
    }
    expect(parseRoute("#/board/x?task=1")).toEqual({ page: "overview" });
    expect(parseRoute("#/board/x")).toEqual({ page: "overview" });
    expect(parseRoute("#/audit")).toEqual({ page: "audit", tab: "summary", q: "" });
    expect(parseRoute("#/system")).toEqual({ page: "system" });
    expect(parseRoute("#/audit/hosts")).toEqual({ page: "audit", tab: "hosts", q: "" });
    expect(parseRoute("#/audit/tasks?q=task%3D12%20")).toEqual({ page: "audit", tab: "tasks", q: "task=12 " });
    expect(parseRoute("#/settings")).toEqual({ page: "settings", section: "general" });
    expect(parseRoute("#/settings/network")).toEqual({ page: "settings", section: "network" });
    expect(parseRoute("#/settings/gitlab")).toEqual({ page: "settings", section: "gitlab" });
    expect(parseRoute("#/settings/webui")).toEqual({ page: "settings", section: "webui" });
    expect(parseRoute("#/settings/packages")).toEqual({ page: "settings", section: "packages" });
    expect(parseRoute("#/settings/secrets")).toEqual({ page: "settings", section: "secrets" });
  });

  it("不認得的路徑回總覽", () => {
    for (const h of ["#/nope", "#/settings/web", "#/settings/General", "#/settings/gitlab ", "#/settings/config", "#/tasks/0", "#/tasks/01", "#/tasks/1x", "#/agents/Main", "#/agents/-x", "#/agents/a%2Fb", "#/agents/main/x", "#/environments/new_", "#/environments/..", "#/settings/network/x", "#/../tasks", "#//evil.example", "#/__proto__", "#/constructor", "#/settings/toString"]) {
      expect(parseRoute(h)).toEqual({ page: "overview" });
    }
  });

  it("詳細頁：Agent、任務、Environment (新增為 _new)；舊的設定 → Environment 轉到新頁面", () => {
    expect(parseRoute("#/agents/main")).toEqual({ page: "agent", name: "main" });
    expect(parseRoute("#/agents/auto-1/")).toEqual({ page: "agent", name: "auto-1" });
    expect(parseRoute("#/tasks?id=12")).toEqual({ page: "tasks", id: 12 });
    expect(parseRoute("#/tasks/12")).toEqual({ page: "tasks", id: 12 });
    for (const h of ["#/tasks?id=0", "#/tasks?id=01", "#/tasks?id=1x", "#/tasks?id=1&id=2", "#/tasks?x=1", `#/tasks?id=${"9".repeat(11)}`]) expect(parseRoute(h)).toEqual({ page: "tasks", id: null });
    expect(parseRoute("#/environments")).toEqual({ page: "environments" });
    expect(parseRoute("#/environments/web")).toEqual({ page: "environment", name: "web" });
    expect(parseRoute("#/environments/_new")).toEqual({ page: "environment", name: null });
    expect(parseRoute("#/settings/environment")).toEqual({ page: "environments" });
    expect(parseRoute("#/audit/auto")).toEqual({ page: "audit", tab: "auto", q: "" });
    expect(parseRoute("#/audit/daemon")).toEqual({ page: "audit", tab: "daemon", q: "" });
  });

  it("稽核的分頁與關鍵字：只認 q、解碼失敗或過長時忽略", () => {
    for (const h of ["#/audit/prompts", "#/audit/Host", "#/audit/host/x", "#/audit/__proto__"]) {
      expect(parseRoute(h)).toEqual({ page: "overview" });
    }
    for (const h of ["#/audit/host?q=%E0%A4%A", "#/audit/host?x=1", "#/audit/host?q=a&q=b", "#/audit/host?q=a&size=1000", `#/audit/host?q=${"a".repeat(101)}`]) {
      expect(parseRoute(h)).toEqual({ page: "audit", tab: "host", q: "" });
    }
    expect(parseRoute(`#/audit/host?q=${"字".repeat(100)}`)).toEqual({ page: "audit", tab: "host", q: "字".repeat(100) });
  });

  it("href 與 parseRoute 互逆", () => {
    const routes: Route[] = [
      { page: "overview" },
      { page: "agents" },
      { page: "tasks", id: null },
      { page: "approvals" },
      { page: "overview", task: 7 },
      { page: "system" },
      { page: "agent", name: "auto-1" },
      { page: "tasks", id: 12 },
      { page: "environments" },
      { page: "environment", name: "web" },
      { page: "environment", name: null },
      { page: "audit", tab: "daemon", q: "" },
      { page: "audit", tab: "summary", q: "" },
      { page: "audit", tab: "host", q: "web_login" },
      { page: "audit", tab: "tasks", q: "task=12 &x=/#?" },
      { page: "settings", section: "general" },
      { page: "settings", section: "agent" },
      { page: "settings", section: "gitlab" },
      { page: "settings", section: "auto" },
      { page: "settings", section: "db" },
      { page: "settings", section: "webui" },
      { page: "settings", section: "network" },
      { page: "settings", section: "packages" },
      { page: "settings", section: "secrets" },
    ];
    for (const r of routes) expect(parseRoute(href(r))).toEqual(r);
  });
});
