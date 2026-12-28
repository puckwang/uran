// 放寬與不受信任的確認：不受信任的任務立即開始、沒有開任務佇列的 Agent、環境的同名與放寬、
// 白名單的一鍵允許與移除、internal note 的勾選 (docs/web/screens.md、gitlab.md、chats.md)。
import { expect, test, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("不受信任的任務：列出來源，預設不勾、不勾不能開始；勾選後才送 untrusted_ok", async ({ page, request }) => {
  await login(page);
  const task = page.locator(".blade");
  await page.goto("/#/tasks?id=16");
  await task.getByRole("button", { name: "立即開始" }).click();
  const dlg = page.getByRole("dialog", { name: "立即開始 #16" });
  await expect(dlg.locator(".lz-warn")).toContainText("這個任務不受信任");
  await expect(dlg.locator(".risk-facts")).toContainText("GitLab");
  await expect(dlg.getByRole("link", { name: /^MR !/ })).toHaveAttribute("href", /^https:\/\/gitlab\.example\.com\//);
  const ok = dlg.getByRole("checkbox", { name: "我看過來源與內容，仍要開始" });
  const start = dlg.getByRole("button", { name: "開始", exact: true });
  await expect(ok).not.toBeChecked();
  await expect(start).toBeDisabled();
  // Enter 送出表單也不行
  await dlg.getByRole("radio", { name: "開一段新對話" }).press("Enter");
  expect(await (await request.get("/__e2e/started")).json()).toEqual([]);
  await ok.check();
  await start.click();
  await expect(page).toHaveURL(/#\/chats\/[0-9a-f-]{36}$/);
  expect(await (await request.get("/__e2e/started")).json()).toEqual([{ task_id: 16, agent: "auto-1", untrusted_ok: true }]);
});

test("受信任的任務不問、不送 untrusted_ok", async ({ page, request }) => {
  await login(page);
  await page.goto("/#/tasks?id=18");
  await page.locator(".blade").getByRole("button", { name: "立即開始" }).click();
  const dlg = page.getByRole("dialog", { name: "立即開始 #18" });
  await expect(dlg.getByRole("checkbox")).toHaveCount(0);
  await dlg.getByRole("button", { name: "開始", exact: true }).click();
  await expect(page).toHaveURL(/#\/chats\/[0-9a-f-]{36}$/);
  expect(await (await request.get("/__e2e/started")).json()).toEqual([{ task_id: 18, agent: "auto-1", untrusted_ok: null }]);
});

test("只列開著任務佇列的 Agent；都沒開時說明原因並連到工作模式", async ({ page, request }) => {
  await login(page);
  await page.goto("/#/tasks?id=18");
  const start = page.locator(".blade").getByRole("button", { name: "立即開始" });
  await start.click();
  const dlg = page.getByRole("dialog", { name: "立即開始 #18" });
  await dlg.getByRole("combobox", { name: "Agent", exact: true }).click();
  await expect(page.getByRole("listbox").getByRole("option")).toHaveText(["auto-1"]);
  await page.keyboard.press("Escape");
  await dlg.getByRole("button", { name: "取消" }).click();
  await request.get("/__e2e/queue?agents=auto-1&off=1");
  await page.reload();
  await start.click();
  await expect(dlg).toContainText("沒有 Agent 開著任務佇列");
  await expect(dlg.getByRole("button", { name: "開始", exact: true })).toBeDisabled();
  await dlg.getByRole("link", { name: "設定 → 工作模式" }).click();
  await expect(page).toHaveURL(/#\/settings\/modes$/);
});

test("新增環境：同名時擋在欄位，不蓋掉既有的環境；清單讀不到時由伺服器拒絕", async ({ page }) => {
  await login(page);
  await page.goto("/#/environments/_new");
  await page.locator("[name=name]").fill("web");
  await expect(page.locator(".field-e")).toHaveText("已有環境 web，請到它的頁面修改");
  let saved = 0;
  page.on("request", (r) => (saved += r.url().endsWith("/api/environments/save") ? 1 : 0));
  await page.getByRole("button", { name: "建立環境" }).click();
  expect(saved).toBe(0);
  // 清單沒有 web (例如另一個分頁剛建立)
  await page.route("**/api/stream", (r) => r.abort());
  await page.route("**/api/environments", (r) => r.fulfill({ json: [] }));
  await page.reload();
  await page.locator("[name=name]").fill("web");
  const sent = page.waitForRequest("**/api/environments/save");
  await page.getByRole("button", { name: "建立環境" }).click();
  expect((await sent).postDataJSON()).toMatchObject({ name: "web", create: true });
  await expect(page.locator(".field-e")).toHaveText("已有環境 web，請到它的頁面修改");
  await page.unroute("**/api/environments");
  // 清掉名稱才沒有未儲存的內容 (離開時不詢問)
  await page.locator("[name=name]").fill("");
  await page.goto("/#/environments/web");
  await page.reload();
  await expect(page.locator("[name=env-memory]")).toHaveValue("# web\n");
  await expect(page.locator("[name=domains]")).toHaveValue("registry.example.com");
});

test("環境的放寬：含子網域或 * 的項目先確認；一般的項目直接儲存", async ({ page }) => {
  await login(page);
  await page.goto("/#/environments/web");
  const save = page.getByRole("button", { name: "儲存環境設定" });
  await page.locator("[name=domains]").fill("registry.example.com\n.github.com");
  await page.getByRole("navigation", { name: "環境的區塊" }).getByRole("link", { name: "套件", exact: true }).click();
  await page.locator("[name=npm]").fill("react\nvite\n@scope/*");
  await save.click();
  const ask = page.getByRole("dialog", { name: "確認放寬環境" });
  await expect(ask).toContainText(".github.com (含子網域)、npm @scope/*");
  await ask.getByRole("button", { name: "取消" }).click();
  await page.getByRole("navigation", { name: "環境的區塊" }).getByRole("link", { name: "網域", exact: true }).click();
  await page.locator("[name=domains]").fill("registry.example.com\na.example.com");
  await page.getByRole("navigation", { name: "環境的區塊" }).getByRole("link", { name: "套件", exact: true }).click();
  await page.locator("[name=npm]").fill("react\nvite\nleft-pad");
  await save.click();
  await expect(page.getByText("已儲存 web")).toBeVisible();
  await expect(ask).toHaveCount(0);
});

test("Agent 換到較寬的環境先確認", async ({ page }) => {
  await login(page);
  await page.goto("/#/agents/main?section=run");
  await page.getByRole("combobox", { name: "環境" }).click();
  await page.getByRole("option", { name: "web", exact: true }).click();
  await page.getByRole("button", { name: "儲存 Agent 設定" }).click();
  const ask = page.getByRole("dialog", { name: "換到較寬的環境" });
  await expect(ask).toContainText("把 main 換到較寬的環境 web");
  await expect(ask).toContainText("網域 registry.example.com");
  await ask.getByRole("button", { name: "儲存" }).click();
  await expect(page.getByText("已儲存 Agent 設定")).toBeVisible();
});

test("環境的容器沒在執行：Agent 的 CLAUDE.md 顯示原因，不能編輯與儲存", async ({ page, request }) => {
  await login(page);
  const text = "\uFFFD uran: CLAUDE.md is not loaded: the container of environment web is not running. It is shown after a session of this agent starts; saving this text is refused.";
  await request.get(`/__e2e/agent-file?name=reviewer&file=memory&text=${encodeURIComponent(text)}`);
  await page.goto("/#/agents/reviewer?section=claude");
  const file = page.getByRole("region", { name: "CLAUDE.md" });
  await expect(file.getByRole("status")).toContainText("沒有讀入 CLAUDE.md：環境的容器沒在執行");
  await expect(file.locator("[name=memory]")).toBeDisabled();
  await expect(file.locator("[name=memory]")).toHaveValue("");
  await expect(file.getByRole("button", { name: "儲存 CLAUDE.md" })).toBeDisabled();
  // 容器執行後重新整理：可以編輯
  await request.get(`/__e2e/agent-file?name=reviewer&file=memory&text=${encodeURIComponent("# reviewer\n")}`);
  await page.getByRole("button", { name: "重新整理" }).click();
  await expect(file.locator("[name=memory]")).toHaveValue("# reviewer\n");
  await expect(file.locator("[name=memory]")).toBeEnabled();
});

test("一鍵允許：暫停中的到設定恢復，只用自己清單的環境到環境加入", async ({ page }) => {
  await login(page);
  await page.route(/\/api\/audit\/records\?kind=packages/, (r) => r.fulfill({ json: { total: 1, entries: [{ ts: new Date().toISOString(), agent: "web", name: "left-pad", group: "npm", detail: "download 1.3.0", outcome: "deny:not-allowlisted" }] } }));
  await page.goto("/#/audit/packages");
  await expect(page.getByRole("button", { name: "允許", exact: true })).toHaveCount(0);
  await expect(page.getByRole("link", { name: /^到環境加入：環境 web 的套件只用自己的清單/ })).toHaveAttribute("href", "#/environments/web?section=packages");
  await page.route("**/api/settings/network", (r) => r.fulfill({ json: [{ domain: "blocked0.example.com", include_subdomains: false, paused: true }] }));
  await page.goto("/#/audit/hosts");
  await expect(page.getByRole("link", { name: /^已暫停：/ }).first()).toHaveAttribute("href", "#/settings/network");
});

test("移除仍被萬用項目允許的網域：訊息說明仍被哪一筆允許", async ({ page }) => {
  await login(page);
  const add = (domain: string, include_subdomains: boolean) => page.evaluate(([d, s]) => fetch("/api/settings/network", { method: "POST", headers: { "Content-Type": "application/json", "X-Uran-CSRF": localStorage.getItem("uran.csrf")! }, body: JSON.stringify({ domain: d, include_subdomains: s }) }).then((r) => r.status), [domain, include_subdomains] as const);
  expect(await add("wide.example", true)).toBe(200);
  expect(await add("api.wide.example", false)).toBe(200);
  await page.goto("/#/settings/network");
  await page.getByRole("checkbox", { name: "選取 api.wide.example", exact: true }).check();
  await page.getByRole("button", { name: "移除", exact: true }).click();
  await page.getByRole("dialog", { name: "移除網域" }).getByRole("button", { name: "移除", exact: true }).click();
  await expect(page.getByText("已移除 1 個網域；api.wide.example 仍被 .wide.example 允許")).toBeVisible();
});

test("右分割的 Thread：看其餘的核准時左側的主對話不變；全部對話把等你回答的排在最前", async ({ page, request }) => {
  await page.setViewportSize({ width: 1400, height: 900 });
  const { main } = (await (await request.get("/__e2e/coordinator")).json()) as { main: string };
  await login(page);
  // 不用串流的快照，改讀下面的回應
  await page.route("**/api/stream**", (r) => r.abort());
  await page.route(/\/api\/approvals\?status=pending/, (r) => r.fulfill({ json: [90, 91, 92, 93].map((id) => ({ id, action: "package", agent: "reviewer", task_id: 0, summary: "npm x 1.0.0", status: "pending", created: new Date().toISOString(), expires: new Date(Date.now() + 600_000).toISOString() })) }));
  await page.goto(`/#/chats/${main}?side=00000000-0000-4000-8000-000000000004`);
  await page.reload();
  await page.getByRole("region", { name: "Thread" }).getByRole("link", { name: "還有 1 筆" }).click();
  await expect(page).toHaveURL(new RegExp(`#/chats/${main}\\?side=approvals$`));
  await page.goto("/#/chats");
  await expect(page.locator(".ch-all-rows > li").first().locator(".ch-row")).toHaveAttribute("href", `#/chats/${main}`);
});
