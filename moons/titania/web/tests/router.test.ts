import { describe, expect, it } from "vitest";
import { href, parseRoute, type Route } from "../src/lib/router";

describe("parseRoute", () => {
  it("各頁", () => {
    expect(parseRoute("")).toEqual({ page: "overview" });
    expect(parseRoute("#/")).toEqual({ page: "overview" });
    expect(parseRoute("#/agents")).toEqual({ page: "agents" });
    expect(parseRoute("#/tasks/")).toEqual({ page: "tasks" });
    expect(parseRoute("#/approvals")).toEqual({ page: "approvals" });
    expect(parseRoute("#/audit")).toEqual({ page: "audit" });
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

  it("href 與 parseRoute 互逆", () => {
    const routes: Route[] = [
      { page: "overview" },
      { page: "agents" },
      { page: "tasks" },
      { page: "approvals" },
      { page: "audit" },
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
