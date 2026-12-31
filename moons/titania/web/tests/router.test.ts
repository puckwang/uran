import { describe, expect, it } from "vitest";
import { APPROVAL_QUERY, href, navPage, parseRoute, TASK_QUERY, AGENT_USAGE_QUERY, USAGE_QUERY, type Route } from "../src/lib/router";

describe("parseRoute", () => {
  it("各頁", () => {
    expect(parseRoute("")).toEqual({ page: "overview" });
    expect(parseRoute("#/")).toEqual({ page: "overview" });
    expect(parseRoute("#/agents")).toEqual({ page: "agents" });
    expect(parseRoute("#/tasks/")).toEqual({ page: "tasks", id: null, filter: TASK_QUERY });
    expect(parseRoute("#/approvals")).toEqual({ page: "approvals", filter: APPROVAL_QUERY });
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
    expect(parseRoute("#/system?view=map")).toEqual({ page: "system", map: true });
    for (const q of ["view=list", "view=map&x=1", "view=%6Dap", "map"]) expect(parseRoute(`#/system?${q}`), q).toEqual({ page: "system" });
    expect(parseRoute("#/system/x?view=map")).toEqual({ page: "overview" });
    expect(parseRoute("#/audit/hosts")).toEqual({ page: "audit", tab: "hosts", q: "" });
    expect(parseRoute("#/audit/tasks?q=task%3D12%20")).toEqual({ page: "audit", tab: "tasks", q: "task=12 " });
    expect(parseRoute("#/settings")).toEqual({ page: "settings", section: "general" });
    expect(parseRoute("#/settings/network")).toEqual({ page: "settings", section: "network" });
    expect(parseRoute("#/settings/gitlab")).toEqual({ page: "settings", section: "gitlab" });
    expect(parseRoute("#/settings/webui")).toEqual({ page: "settings", section: "webui" });
    expect(parseRoute("#/settings/packages")).toEqual({ page: "settings", section: "packages" });
    expect(parseRoute("#/settings/secrets")).toEqual({ page: "settings", section: "secrets" });
    expect(parseRoute("#/settings/registries")).toEqual({ page: "settings", section: "registries" });
    expect(parseRoute("#/settings/modes")).toEqual({ page: "settings", section: "modes" });
    expect(parseRoute("#/settings/queue")).toEqual({ page: "settings", section: "queue" });
    expect(parseRoute("#/settings/gitlab-mr")).toEqual({ page: "settings", section: "gitlab-mr" });
    expect(parseRoute("#/settings/github")).toEqual({ page: "settings", section: "github" });
    expect(parseRoute("#/settings/rules")).toEqual({ page: "settings", section: "rules" });
    expect(parseRoute("#/settings/gitlab-push")).toEqual({ page: "settings", section: "gitlab-push" });
    for (const bad of ["#/settings/gitlab/mr", "#/settings/Modes", "#/settings/queue?x=1"]) expect(parseRoute(bad), bad).toEqual({ page: "overview" });
    // Repo 的登記移到 Agent 頁：舊的分頁網址不再是設定的分頁
    expect(parseRoute("#/settings/repos")).toEqual({ page: "overview" });
  });

  it("Agent 頁的區塊 (?section=)：只認已知的區塊，篩選只有「用量」與「對話」有", () => {
    expect(parseRoute("#/agents/main")).toEqual({ page: "agent", name: "main" });
    expect(parseRoute("#/agents/main?section=modes")).toEqual({ page: "agent", name: "main", section: "modes" });
    expect(parseRoute("#/agents/main?section=procs")).toEqual({ page: "agent", name: "main", section: "procs" });
    for (const q of ["section=Modes", "section=modes&section=run", "section=modes&x=1", "section=%6Dodes", "section=", "view=modes", "section=__proto__"]) expect(parseRoute(`#/agents/main?${q}`), q).toEqual({ page: "overview" });
    // 篩選接在區塊後面；Agent 由路徑決定，不能另外指定
    for (const q of ["section=usage&", "section=usage&agent=dev", "section=usage&range=2h", "section=usage&range=7d&range=1h", "range=1h&section=usage", "section=chats&range=1h", "section=chats&q=", "section=run&q=x", "section=usage&section=run", "section=usage&__proto__=1"]) expect(parseRoute(`#/agents/main?${q}`), q).toEqual({ page: "overview" });
    // 預設 (7 天) 與空白的關鍵字不寫；其他區塊不帶
    expect(href({ page: "agent", name: "main", section: "usage", usage: { ...AGENT_USAGE_QUERY, agent: "dev", q: " " } })).toBe("#/agents/main?section=usage");
    expect(href({ page: "agent", name: "main", section: "chats", q: " " })).toBe("#/agents/main?section=chats");
    expect(href({ page: "agent", name: "main", section: "run", usage: { ...AGENT_USAGE_QUERY, range: "1h" }, q: "x" })).toBe("#/agents/main?section=run");
    expect(parseRoute("#/agents?section=modes")).toEqual({ page: "overview" });
    expect(href({ page: "agent", name: "main", section: "context" })).toBe("#/agents/main?section=context");
    expect(href({ page: "agent", name: "main" })).toBe("#/agents/main");
    expect(parseRoute(href({ page: "agent", name: "auto-1", section: "repos" }))).toEqual({ page: "agent", name: "auto-1", section: "repos" });
  });

  it("遠端對話：Agent 名稱與小寫的 UUID，其他的不猜", () => {
    const id = "0f8fad5b-d9cb-469f-a165-70867728950e";
    expect(parseRoute(`#/agents/main/remote/${id}`)).toEqual({ page: "remoteChat", name: "main", id });
    for (const p of [`main/remote/${id.toUpperCase()}`, `main/remote/${id}/x`, "main/remote", "main/remote/..", `Main/remote/${id}`, `main/Remote/${id}`, `../remote/${id}`]) expect(parseRoute(`#/agents/${p}`), p).toEqual({ page: "overview" });
    expect(navPage({ page: "remoteChat", name: "main", id })).toBe(navPage({ page: "agent", name: "main" }));
  });

  it("對話：清單與小寫的 UUID", () => {
    const id = "0f8fad5b-d9cb-469f-a165-70867728950e";
    expect(parseRoute("#/chats")).toEqual({ page: "chats", id: null });
    expect(parseRoute(`#/chats/${id}`)).toEqual({ page: "chats", id });
    expect(href({ page: "chats", id })).toBe(`#/chats/${id}`);
    expect(href({ page: "chats", id: null })).toBe("#/chats");
    for (const bad of [id.toUpperCase(), `{${id}}`, `urn:uuid:${id}`, id.replace(/-/g, ""), `${id}0`, `${id}/x`, "..", encodeURIComponent(id).replace("-", "%2D")]) {
      expect(parseRoute(`#/chats/${bad}`)).toEqual({ page: "overview" });
    }
    expect(parseRoute("#/chats?id=1")).toEqual({ page: "chats", id: null });
    // 右分割的 Thread：只認 side=<小寫 UUID>；不合格或與開啟的對話相同時只開對話
    const t = "1e2f3a4b-0000-4000-8000-00000000000a";
    expect(parseRoute(`#/chats/${id}?side=${t}`)).toEqual({ page: "chats", id, side: t });
    expect(href({ page: "chats", id, side: t })).toBe(`#/chats/${id}?side=${t}`);
    // 核准：只認小寫的 approvals
    expect(parseRoute(`#/chats/${id}?side=approvals`)).toEqual({ page: "chats", id, side: "approvals" });
    for (const bad of ["side=Approvals", "side=approvals&x=1", "side=approvals%20"]) expect(parseRoute(`#/chats/${id}?${bad}`)).toEqual({ page: "chats", id });
    for (const bad of [`x=1`, `side=${t.toUpperCase()}`, `side=${t}&side=${t}`, `side=${encodeURIComponent(t).replace("-", "%2D")}`, `side=${id}`, `side=../${t}`]) {
      expect(parseRoute(`#/chats/${id}?${bad}`)).toEqual({ page: "chats", id });
    }
    // 新對話 (new 不是 UUID，不會與對話 id 重複)；agent 要是合法的名稱
    expect(parseRoute("#/chats/new")).toEqual({ page: "newChat", agent: null });
    expect(parseRoute("#/chats/new?agent=main")).toEqual({ page: "newChat", agent: "main" });
    expect(href({ page: "newChat", agent: null })).toBe("#/chats/new");
    expect(href({ page: "newChat", agent: "rev-1" })).toBe("#/chats/new?agent=rev-1");
    expect(navPage({ page: "newChat", agent: null })).toBe("newChat");
    for (const bad of ["#/chats/new?agent=", "#/chats/new?agent=Main", "#/chats/new?agent=a%2Fb", "#/chats/new?agent=main&x=1", "#/chats/new?agent=main&agent=x", "#/chats/New", "#/chats/new/x", "#/chats/new?id=1"]) {
      expect(parseRoute(bad)).toEqual({ page: "overview" });
    }
  });

  it("不認得的路徑回總覽", () => {
    for (const h of ["#/nope", "#/settings/web", "#/settings/General", "#/settings/gitlab ", "#/settings/config", "#/tasks/0", "#/tasks/01", "#/tasks/1x", "#/agents/Main", "#/agents/-x", "#/agents/a%2Fb", "#/agents/main/x", "#/environments/new_", "#/environments/..", "#/settings/network/x", "#/../tasks", "#//evil.example", "#/__proto__", "#/constructor", "#/settings/toString"]) {
      expect(parseRoute(h)).toEqual({ page: "overview" });
    }
  });

  it("詳細頁：Agent、任務、Environment (新增為 _new)；舊的設定 → Environment 轉到新頁面", () => {
    expect(parseRoute("#/agents/main")).toEqual({ page: "agent", name: "main" });
    expect(parseRoute("#/agents/auto-1/")).toEqual({ page: "agent", name: "auto-1" });
    for (const status of ["human", "running", "failed", "all"] as const) {
      const r: Route = { page: "tasks", id: null, filter: { ...TASK_QUERY, status } };
      expect(href(r)).toBe(`#/tasks?status=${status}`);
      expect(parseRoute(href(r))).toEqual(r);
    }
    for (const bad of ["claimed", "Human", "", "toString"]) expect(parseRoute(`#/tasks?status=${bad}`)).toEqual({ page: "tasks", id: null, filter: TASK_QUERY });
    expect(parseRoute("#/tasks?id=12")).toEqual({ page: "tasks", id: 12, filter: TASK_QUERY });
    expect(parseRoute("#/tasks/12")).toEqual({ page: "tasks", id: 12, filter: TASK_QUERY });
    for (const h of ["#/tasks?id=0", "#/tasks?id=01", "#/tasks?id=1x", "#/tasks?id=1&id=2", "#/tasks?x=1", `#/tasks?id=${"9".repeat(11)}`]) expect(parseRoute(h)).toEqual({ page: "tasks", id: null, filter: TASK_QUERY });
    expect(parseRoute("#/environments")).toEqual({ page: "environments" });
    expect(parseRoute("#/environments/web")).toEqual({ page: "environment", name: "web" });
    expect(parseRoute("#/environments/_new")).toEqual({ page: "environment", name: null });
    expect(parseRoute("#/settings/environment")).toEqual({ page: "environments" });
    expect(parseRoute("#/audit/auto")).toEqual({ page: "audit", tab: "runs", q: "" });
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

  it("用量、全部對話、流程、稽核的篩選寫進網址，來回一致", () => {
    const cases: [Route, string][] = [
      [{ page: "usage", filter: { range: "7d", agent: "dev", model: "claude-opus[1m]", tool: "mcp__uran__push", q: "a&b" } }, "#/usage?range=7d&agent=dev&model=claude-opus%5B1m%5D&tool=mcp__uran__push&q=a%26b"],
      [{ page: "agent", name: "dev", section: "usage", usage: { ...AGENT_USAGE_QUERY, range: "1h", tool: "Bash" } }, "#/agents/dev?section=usage&range=1h&tool=Bash"],
      [{ page: "agent", name: "dev", section: "chats", q: "修 & 正" }, "#/agents/dev?section=chats&q=%E4%BF%AE%20%26%20%E6%AD%A3"],
      [{ page: "chats", id: null, filter: { agent: "dev", q: "修正" } }, "#/chats?agent=dev&q=%E4%BF%AE%E6%AD%A3"],
      [{ page: "flows", open: null, status: "failed" }, "#/flows?status=failed"],
      [{ page: "flows", open: { kind: "run", id: 3 }, status: "done" }, "#/flows/run-3?status=done"],
      [{ page: "flows", open: { kind: "flow", id: 3 }, section: "runs" }, "#/flows/3?section=runs"],
      [{ page: "flows", open: { kind: "flow", id: 3 }, status: "done", section: "versions" }, "#/flows/3?status=done&section=versions"],
      [{ page: "audit", tab: "hosts", q: "", filter: { days: 1, outcome: "blocked" } }, "#/audit/hosts?days=1&outcome=blocked"],
      [{ page: "audit", tab: "tools", q: "git", all: true, filter: { agent: "dev" } }, "#/audit/tools?q=git&all=1&agent=dev"],
      [{ page: "audit", tab: "host", q: "", filter: { category: "all", origin: "cli", event: "web_login" } }, "#/audit/host?category=all&origin=cli&event=web_login"],
      [{ page: "audit", tab: "daemon", q: "x", filter: { level: "error" } }, "#/audit/daemon?q=x&level=error"],
    ];
    for (const [r, h] of cases) {
      expect(href(r)).toBe(h);
      expect(parseRoute(h)).toEqual(r);
    }
    // 預設值與只有空白的關鍵字不寫
    expect(href({ page: "usage", filter: { ...USAGE_QUERY, q: " " } })).toBe("#/usage");
    expect(href({ page: "chats", id: null, filter: { agent: "", q: " " } })).toBe("#/chats");
  });

  it("不合格的篩選整個忽略，不會只套用一部分", () => {
    for (const bad of ["range=2h", "range=7d&range=1h", "agent=Dev", "agent=..%2Fx", "agent=dev&x=1", "range=7d&agent=", "q=%E4", `model=${"a".repeat(101)}`, "__proto__=1", "Range=7d"]) expect(parseRoute(`#/usage?${bad}`), bad).toEqual({ page: "usage" });
    for (const bad of ["agent=dev&agent=main", "agent=Dev", "status=done"]) expect(parseRoute(`#/chats?${bad}`), bad).toEqual({ page: "chats", id: null });
    for (const bad of ["status=nope", "status=done&status=failed", "status=Done", "x=1"]) expect(parseRoute(`#/flows?${bad}`), bad).toEqual({ page: "flows", open: null });
    // 結果依分頁：與伺服器收的相同
    for (const bad of ["outcome=blocked", "outcome=all", "outcome=Failed", "days=2", "days=07", "days=7&outcome=failed&x=1", "all=1", "category=all"]) expect(parseRoute(`#/audit/tools?${bad}`), bad).toEqual({ page: "audit", tab: "tools", q: "" });
    for (const [tab, bad] of [["hosts", "outcome=failed"], ["hosts", "agent=dev"], ["rejected", "outcome=failed"], ["summary", "q=x"], ["daemon", "level=debug"], ["daemon", "q=x&all=1"], ["host", "event=Web"]] as const) expect(parseRoute(`#/audit/${tab}?${bad}`), bad).toEqual({ page: "audit", tab, q: "" });
  });

  it("已處理的決定者：只和已處理一起用", () => {
    const f = { ...APPROVAL_QUERY, status: "done" as const, by: "agent" as const };
    expect(href({ page: "approvals", filter: f })).toBe("#/approvals?status=done&by=agent");
    expect(parseRoute("#/approvals?status=done&by=agent")).toEqual({ page: "approvals", filter: f });
    for (const bad of ["by=user", "status=pending&by=user", "status=done&by=agent%3Amain", "status=done&by="]) expect(parseRoute(`#/approvals?${bad}`), bad).toEqual({ page: "approvals", filter: APPROVAL_QUERY });
  });

  it("href 與 parseRoute 互逆", () => {
    const routes: Route[] = [
      { page: "overview" },
      { page: "agents" },
      { page: "tasks", id: null, filter: TASK_QUERY },
      { page: "approvals", filter: APPROVAL_QUERY },
      { page: "overview", task: 7 },
      { page: "system" },
      { page: "system", map: true },
      { page: "remoteChat", name: "main", id: "0f8fad5b-d9cb-469f-a165-70867728950e" },
      { page: "environment", name: "web", section: "ssh" },
      { page: "agent", name: "auto-1" },
      { page: "tasks", id: 12, filter: TASK_QUERY },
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
      { page: "settings", section: "db" },
      { page: "settings", section: "webui" },
      { page: "settings", section: "network" },
      { page: "settings", section: "packages" },
      { page: "settings", section: "secrets" },
      { page: "settings", section: "registries" },
    ];
    for (const r of routes) expect(parseRoute(href(r))).toEqual(r);
  });
});
