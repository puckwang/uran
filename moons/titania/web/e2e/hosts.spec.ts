// 加入的主機：清單合在一起、同編號的項目在各自的那一台操作、連不上時照常使用 (docs/hosts.md)

import { expect, test, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/approvals?reset=1");
  await request.get("/__e2e/reset");
});

// 測試在 Node 執行，但不安裝 @types/node：只宣告用到的
declare const Buffer: { from(s: string): never };

const seg = (page: Page) => page.getByRole("group", { name: "主機" });

test("沒有加入主機時不出現主機的介面", async ({ page }) => {
  await login(page);
  for (const at of ["#/", "#/tasks", "#/approvals", "#/chats", "#/agents"]) {
    await page.goto(`/${at}`);
    await expect(page.locator("#main h1").first()).toBeAttached();
    await expect(page.locator(".host-bar, .host-tag")).toHaveCount(0);
  }
});

test("系統頁看其他主機的狀態與加入的指令；其他主機的系統頁沒有", async ({ page, request }) => {
  await login(page);
  await page.goto("/#/system");
  await page.getByRole("button", { name: "其他主機" }).click();
  const panel = page.locator(".blade");
  await expect(panel).toContainText("uran host add vm");
  await expect(panel.locator(".hosts-list")).toHaveCount(0);
  await request.get("/__e2e/hosts?set=build-box");
  await page.reload();
  await page.getByRole("button", { name: "其他主機" }).click();
  await expect(panel.locator("li")).toContainText("已連線");
  await expect(panel).toContainText("uran host remove build-box");
  await page.goto("/#/h/build-box/system");
  await expect(page.getByRole("heading", { name: "系統" })).toBeVisible();
  await expect(page.getByRole("button", { name: "其他主機" })).toHaveCount(0);
  await expect(panel).toHaveCount(0);
});

test("任務合在一起；選一台後只看它的，換頁還在", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/tasks");
  const rows = page.locator("tbody tr").filter({ hasText: "修正登入流程" });
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(1).locator(".host-tag")).toHaveText("build-box");
  await rows.nth(1).getByRole("link", { name: /修正登入流程/ }).click();
  await expect(page).toHaveURL(/#\/h\/build-box\/tasks\?id=12/);
  await seg(page).getByRole("button", { name: "build-box" }).click();
  await expect(rows).toHaveCount(1);
  await seg(page).getByRole("button", { name: "這台電腦" }).click();
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).not.toContainText("(build-box)");
  await page.goto("/#/");
  await expect(seg(page).getByRole("button", { name: "這台電腦" })).toHaveAttribute("aria-pressed", "true");
});

test("同編號的核准只送到它所在的那一台", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/approvals");
  const card = page.locator("article").filter({ has: page.locator(".host-tag", { hasText: "build-box" }) });
  await expect(card).toHaveCount(1);
  await card.getByRole("button", { name: "拒絕" }).click();
  await expect.poll(async () => ((await (await request.get("/__e2e/host-calls")).json()) as { host: string; path: string }[]).map((c) => `${c.host} ${c.path}`)).toEqual([expect.stringMatching(/^build-box \/api\/approvals\/\d+\/deny$/)]);
  // 這台電腦的同一個編號沒有動
  await expect(page.locator("article").filter({ hasNot: page.locator(".host-tag") })).toHaveCount(1);
});

test("一台連不上：說明原因，其他的照常", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box,old-mac:failed,lab:version");
  await login(page);
  await page.goto("/#/tasks");
  // 和「與 uran 失去連線」同一種橫幅：在頂列下方，不在頁面內
  const down = page.locator(".offline.hosts-down");
  await expect(down.locator(".host-down")).toHaveCount(2);
  await expect(down.locator(".host-down").first()).toContainText("連不上 old-mac");
  await expect(down.locator(".host-down").nth(1)).toContainText("lab 的 uran 是 0.8.0");
  await expect(page.locator("#main .host-down")).toHaveCount(0);
  await expect(page.locator("tbody tr").filter({ hasText: "修正登入流程" })).toHaveCount(2);
  // 只看一台時只說那一台；看連得上的就沒有
  await seg(page).getByRole("button", { name: "lab" }).click();
  await expect(down.locator(".host-down")).toHaveCount(1);
  await seg(page).getByRole("button", { name: "build-box" }).click();
  await expect(down).toHaveCount(0);
});

test("窄螢幕以下拉選主機", async ({ page, request }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await request.get("/__e2e/hosts?set=build-box,old-mac:failed,lab:version");
  await login(page);
  await page.goto("/#/tasks");
  await expect(seg(page)).toHaveCount(0);
  await page.locator(".host-bar").getByRole("combobox").click();
  await page.getByRole("option", { name: "old-mac" }).click();
  await expect(page.locator(".hosts-down .host-down")).toHaveCount(1);
  await expect(page.locator(".hosts-down")).toContainText("連不上 old-mac");
});

test("那一台沒有允許時，它的設定只能看", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/h/build-box/agents");
  await expect(page.locator(".host-note")).toContainText("build-box 的設定只能看");
  await expect(page.getByRole("button", { name: "新增 Agent" })).toBeDisabled();
  await seg(page).getByRole("button", { name: "這台電腦" }).click();
  await expect(page).toHaveURL(/#\/agents$/);
  await expect(page.getByRole("button", { name: "新增 Agent" })).toBeEnabled();
});

const following = (f: object) => `/__e2e/hosts?set=build-box&follow=${encodeURIComponent(JSON.stringify({ done: true, restart: false, ...f }))}`;

test("設定跟著這台電腦的主機：只能改每台不同的", async ({ page, request }) => {
  await request.get(following({}));
  await login(page);
  await page.goto("/#/h/build-box/settings/network");
  await expect(page.locator(".host-note")).toContainText("build-box 的設定跟著這台電腦");
  await page.getByRole("button", { name: "新增", exact: true }).click();
  await expect(page.getByRole("dialog").locator("button[type=submit]")).toBeDisabled();
  await page.goto("/#/h/build-box/settings/agent");
  await page.getByRole("textbox", { name: "記憶體" }).fill("3g");
  await page.getByRole("button", { name: /^儲存/ }).click();
  await expect.poll(async () => ((await (await request.get("/__e2e/host-calls")).json()) as { path: string }[]).map((c) => c.path)).toEqual(["/api/settings/config"]);
  await page.goto("/#/h/build-box/settings/secrets");
  await expect(page.getByText("只能在 build-box 改")).toBeVisible();
  await expect(page.locator("input[type=password]").first()).toBeDisabled();
  await page.goto("/#/h/build-box/environments/default?section=ssh");
  await expect(page.getByRole("button", { name: "加入主機" })).toBeDisabled();
});

test("系統頁列出跟著的進度、還缺的 Secret 與另外允許的", async ({ page, request }) => {
  await request.get(
    following({
      missing: [{ kind: "env_secret", environment: "web", name: "API_TOKEN" }],
      extras: [{ kind: "domain", value: "example.org" }],
      kept: ["old-agent"],
    }),
  );
  await login(page);
  await page.goto("/#/system");
  await page.getByRole("button", { name: "其他主機" }).click();
  const panel = page.locator(".blade");
  await expect(panel).toContainText("設定跟著這台電腦");
  await expect(panel).toContainText("還缺 1 個 Secret 或金鑰");
  await expect(panel).toContainText("uran env secret set web API_TOKEN");
  await expect(panel).toContainText("只在 build-box：old-agent");
  await panel.getByRole("button", { name: "移除 example.org" }).click();
  await expect.poll(async () => (await (await request.get("/__e2e/host-calls")).json()) as unknown[]).toEqual([{ host: "build-box", path: "/api/follow/drop", body: { kind: "domain", value: "example.org" } }]);
});

test("這台的設定跟著別台：設定頁只能看", async ({ page, request }) => {
  await request.get(`/__e2e/restart?set=${encodeURIComponent(JSON.stringify({ follows: "mac" }))}`);
  await login(page);
  await page.goto("/#/agents");
  await expect(page.locator(".host-note")).toContainText("這台的設定跟著 mac");
  await expect(page.getByRole("button", { name: "新增 Agent" })).toBeDisabled();
  await page.goto("/#/environments/default?section=secrets");
  await expect(page.getByRole("button", { name: "新增 Secret" })).toBeDisabled();
});

test("在合在一起的頁新增任務：選了主機就在那一台建立", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box,old-mac:failed");
  await login(page);
  await page.goto("/#/tasks");
  await page.getByRole("button", { name: "新增", exact: true }).click();
  const dlg = page.getByRole("dialog");
  await dlg.getByRole("combobox", { name: "主機" }).click();
  await page.getByRole("option", { name: "build-box" }).click();
  await dlg.getByLabel("標題").fill("在那台做");
  await dlg.locator("button[type=submit]").click();
  await expect.poll(async () => (await (await request.get("/__e2e/host-calls")).json()) as unknown[]).toEqual([{ host: "build-box", path: "/api/tasks", body: expect.objectContaining({ title: "在那台做" }) }]);
});

test("在其他主機的對話：送訊息、附檔案、回答權限詢問都送到那一台", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  const { main } = (await (await request.get("/__e2e/coordinator")).json()) as { main: string };
  await login(page);
  const local: string[] = [];
  page.on("request", (r) => {
    const path = new URL(r.url()).pathname;
    // 導覽與首頁照常讀這台的清單；讀某一個對話、寫入都不行
    if (path.startsWith("/api/chats/") || (r.method() === "POST" && path !== "/api/stream" && !path.startsWith("/api/h/"))) local.push(`${r.method()} ${path}`);
  });
  await page.goto(`/#/h/build-box/chats/${main}`);
  await expect(page.locator(".ch-head .host-tag")).toHaveText("build-box");
  const box = page.locator("form.cmp textarea").first();
  await page.locator("form.cmp input[type=file]").first().setInputFiles([{ name: "log.txt", mimeType: "text/plain", buffer: Buffer.from("x") }]);
  await box.fill("繼續");
  await box.press("Enter");
  const calls = async () => ((await (await request.get("/__e2e/host-calls")).json()) as { host: string; path: string }[]).map((c) => c.path);
  await expect.poll(calls).toContain("/api/chats/upload");
  // Thread 的權限詢問：在那一台回答
  const waiting = page.locator("a.co-card").filter({ hasText: "等你" }).first();
  await expect(waiting).toHaveAttribute("href", new RegExp(`^#/h/build-box/chats/${main}\\?side=`));
  await waiting.click();
  await page.locator("#ch-side").getByRole("button", { name: /^允許/ }).first().click();
  await expect.poll(calls).toContain("/api/chats/permit");
  expect(local).toEqual([]);
});

test("其他主機的轉送：網址是這台電腦的 port，可以更換；永久轉送只能在那一台改", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/h/build-box/environments");
  const row = page.getByRole("table", { name: "web 的轉送" }).locator("tbody tr").first();
  await expect(row.getByRole("link")).toHaveAttribute("href", "http://127.0.0.1:8081");
  await expect(row.getByRole("button", { name: "停止轉送 8080" })).toBeDisabled();
  const change = row.getByRole("button", { name: "更換 8080 在這台電腦的 port" });
  await change.click();
  const dlg = page.getByRole("dialog");
  await dlg.getByLabel("這台電腦的 port").fill("9999");
  await dlg.getByRole("button", { name: "儲存" }).click();
  await expect(dlg.getByText("這台電腦的 port 9999 已被占用")).toBeVisible();
  await dlg.getByLabel("這台電腦的 port").fill("9000");
  await dlg.getByRole("button", { name: "儲存" }).click();
  await expect(dlg).toBeHidden();
  await expect(row.getByRole("link")).toHaveAttribute("href", "http://127.0.0.1:9000");
  // 設定頁唯讀，但暫時轉送可以：送到那一台
  await page.getByRole("button", { name: "轉送 default 的 5173" }).click();
  await expect(page.getByRole("menuitem", { name: "永久轉送 default 的 5173" })).toBeDisabled();
  await page.getByRole("menuitem", { name: "暫時轉送 default 的 5173" }).click();
  await dlg.getByRole("button", { name: "確認轉送" }).click();
  await expect(page.locator("#toasts")).toContainText("已轉送，網址在「轉送」");
  const calls = (await (await request.get("/__e2e/host-calls")).json()) as { host: string; path: string }[];
  expect(calls.map((c) => `${c.host} ${c.path}`)).toEqual([" /api/hosts/port", "build-box /api/forwards/start"]);
});

test("主對話在其他主機開的 Thread：列在面板，右分割與封存都在那一台", async ({ page, request }) => {
  const { main } = (await (await request.get("/__e2e/coordinator")).json()) as { main: string };
  await request.get("/__e2e/hosts?set=build-box&far=1");
  await login(page);
  await page.goto(`/#/chats/${main}`);
  const board = page.getByRole("complementary", { name: "Thread" });
  const card = board.getByRole("listitem").filter({ hasText: "在 build-box 跑整合測試" });
  await expect(card.locator(".host-tag")).toHaveText("build-box");
  await card.getByRole("link").first().click();
  await expect(page).toHaveURL(/\?side=build-box\/30000000-0000-4000-8000-000000000001$/);
  const side = page.locator("#ch-side");
  await expect(side.getByRole("heading", { name: "在 build-box 跑整合測試" })).toBeVisible();
  await expect(side.locator(".host-tag").first()).toHaveText("build-box");
  // 即時更新也讀那一台的：向這台電腦要會是「找不到對話」
  await page.waitForTimeout(500);
  await expect(page.locator("#toasts .toast")).toHaveCount(0);
  await side.getByRole("button", { name: "停止" }).click();
  await expect.poll(async () => ((await (await request.get("/__e2e/host-calls")).json()) as { host: string; path: string }[]).map((c) => `${c.host} ${c.path}`)).toEqual(["build-box /api/chats/stop"]);
  // 整頁：回得到這台電腦的主對話
  await page.goto("/#/h/build-box/chats/30000000-0000-4000-8000-000000000001");
  await page.getByRole("link", { name: "主對話" }).click();
  await expect(page).toHaveURL(/#\/chats\/[0-9a-f-]{36}$/);
});

test("可指揮的 Agent 可以選其他主機的；「全部」不包含它們", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/agents/main?section=modes");
  const scope = page.getByRole("group", { name: "其他 Agent" });
  await scope.getByRole("button", { name: "全部" }).click();
  const far = page.getByRole("group", { name: "可指揮的其他主機的 Agent" });
  await far.getByText("reviewer").click();
  const saved = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await page.getByRole("button", { name: "儲存" }).click();
  await expect(page.getByRole("dialog")).toContainText("可指揮 build-box/reviewer");
  await page.getByRole("dialog").getByRole("button", { name: /^(儲存|放寬)/ }).click();
  expect((await saved).postDataJSON()).toMatchObject({ coordinates: ["*", "build-box/reviewer"] });
});

test("流程的步驟可以選其他主機的 Agent，對話在那一台開啟", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/flows/1");
  await page.locator(".fl-node").filter({ hasText: "實作" }).click();
  const who = page.getByRole("group", { name: "由誰做" });
  await who.getByRole("checkbox", { name: /^reviewer\s*build-box$/ }).check();
  const saved = page.waitForRequest((r) => r.url().endsWith("/api/flows/save"));
  await page.getByRole("button", { name: "儲存流程" }).click();
  const def = (await saved).postDataJSON() as { def: { nodes: { id: string; agents: string[] }[] } };
  expect(def.def.nodes.find((n) => n.id === "dev")!.agents).toContain("build-box/reviewer");
  // 執行中的步驟
  await page.getByRole("button", { name: "執行" }).click();
  await page.getByRole("dialog").getByLabel("任務").fill("修登入");
  await page.getByRole("dialog").getByRole("button", { name: "開始" }).click();
  await expect(page).toHaveURL(/#\/flows\/run-\d+$/);
  await request.get("/__e2e/flow-live?far=build-box&off=1");
  await page.reload();
  await page.locator(".fl-node").filter({ hasText: "實作" }).click();
  const seat = page.locator(".fl-seat").first();
  await expect(page.locator(".fl-step").first()).toContainText("等主機連上");
  await expect(seat.locator(".host-tag")).toHaveText("build-box");
  await seat.getByRole("link").click();
  await expect(page).toHaveURL(/#\/h\/build-box\/chats\/30000000-0000-4000-8000-000000000001$/);
  await request.get("/__e2e/flow-gone");
});

test("大廳各台分開：這台沒開啟、那一台開著時，選單連到那一台，說的話送到那一台", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box&on=lobby.enabled");
  await login(page);
  await page.goto("/#/lobby");
  await expect(page.getByText("大廳沒有開啟")).toBeVisible();
  await page.getByRole("navigation", { name: "主要" }).getByRole("link", { name: "大廳" }).click();
  await expect(page).toHaveURL(/#\/h\/build-box\/lobby$/);
  const box = page.getByRole("textbox", { name: "新話題" });
  await box.pressSequentially("@rev");
  await expect(page.getByRole("option")).toHaveCount(1);
  await box.press("Enter");
  await box.pressSequentially("看一下");
  await box.press("Enter");
  const calls = async () => ((await (await request.get("/__e2e/host-calls")).json()) as { host: string; path: string }[]).map((c) => `${c.host} ${c.path}`);
  await expect.poll(calls).toEqual(["build-box /api/lobby/send"]);
  expect(await (await request.get("/__e2e/lobby?calls=1")).json()).toEqual([]);
});

test("新增對話先選設定的 Agent，也可以是其他主機的；連不上時選這台的第一個", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  const set = async (label: string) => {
    await page.goto("/#/settings/webui");
    const pick = page.getByRole("combobox", { name: "新增對話先選的 Agent" });
    await pick.click();
    await page.getByRole("option", { name: label, exact: true }).click();
    await page.getByRole("button", { name: "儲存", exact: true }).click();
    await expect(page.getByText("已儲存")).toBeVisible();
  };
  const agent = page.locator(".ch-hello");
  await page.goto("/#/chats/new");
  await expect(agent).toContainText("main");

  await set("reviewer");
  await page.goto("/#/chats/new");
  await expect(agent).toContainText("要 reviewer 做什麼");
  // 指定的 Agent 優先
  await page.goto("/#/chats/new?agent=main");
  await expect(agent).toContainText("要 main 做什麼");

  await set("build-box/reviewer");
  await page.goto("/#/chats/new");
  await expect(page).toHaveURL(/#\/h\/build-box\/chats\/new$/);
  await expect(agent).toContainText("要 reviewer 做什麼");
  // 改選這台電腦：不再換過去；寫到一半的留在這裡
  await seg(page).getByRole("button", { name: "這台電腦" }).click();
  await expect(page).toHaveURL(/#\/chats\/new$/);
  await expect(agent).toContainText("要 main 做什麼");
  await page.getByRole("textbox", { name: "第一句" }).fill("寫到一半");
  await page.goto("/#/tasks");
  await page.goto("/#/chats/new");
  await expect(page.getByRole("textbox", { name: "第一句" })).toHaveValue("寫到一半");
  await page.getByRole("textbox", { name: "第一句" }).fill("");

  await page.goto("/#/tasks");
  await request.get("/__e2e/hosts?set=build-box:failed");
  await page.goto("/#/chats/new");
  await expect(agent).toContainText("要 main 做什麼");
  await expect(page).toHaveURL(/#\/chats\/new$/);
});
