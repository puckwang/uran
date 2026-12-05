import { describe, expect, it } from "vitest";
import { href, parseRoute, type Route } from "../src/lib/router";

describe("parseRoute", () => {
  it("各頁", () => {
    expect(parseRoute("")).toEqual({ page: "overview" });
    expect(parseRoute("#/")).toEqual({ page: "overview" });
    expect(parseRoute("#/agents")).toEqual({ page: "agents" });
    expect(parseRoute("#/tasks/")).toEqual({ page: "tasks" });
    expect(parseRoute("#/approvals")).toEqual({ page: "approvals" });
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
    for (const h of ["#/nope", "#/settings/web", "#/settings/General", "#/settings/gitlab ", "#/settings/config", "#/tasks/1", "#/settings/network/x", "#/../tasks", "#//evil.example", "#/__proto__", "#/constructor", "#/settings/toString"]) {
      expect(parseRoute(h)).toEqual({ page: "overview" });
    }
  });

  it("稽核的分頁與關鍵字：只認 q、解碼失敗或過長時忽略", () => {
    for (const h of ["#/audit/prompts", "#/audit/Host", "#/audit/host/x", "#/tasks?q=x", "#/audit/__proto__"]) {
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
      { page: "tasks" },
      { page: "approvals" },
      { page: "system" },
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
