// 各頁的篩選：稽核的結果與摘要的連結、log 的等級與關鍵字、任務的 Agent、已處理的決定者、流程執行的狀態、寫進網址。

import { expect, test, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

async function choose(page: Page, name: string, option: string) {
  await page.getByRole("combobox", { name, exact: true }).click();
  await page.getByRole("option", { name: option, exact: true }).click();
}

test.beforeEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

const rows = (page: Page) => page.locator("tbody tr:not(.au-day)");

test("稽核：摘要的數字連到篩選好的清單，時間相同；重新整理後還在，可以改回全部", async ({ page }) => {
  await login(page);
  await page.goto("/#/audit");
  await page.getByRole("link", { name: "封鎖 15" }).click();
  await expect(page).toHaveURL(/#\/audit\/hosts\?days=1&outcome=blocked$/);
  await expect(page.getByRole("combobox", { name: "時間" })).toContainText("過去 1 天");
  await expect(rows(page).first()).toBeVisible();
  for (const t of await rows(page).locator("td:nth-child(6)").allTextContents()) expect(t).toContain("封鎖");
  await page.reload();
  await expect(page.getByRole("combobox", { name: "結果" })).toContainText("封鎖");
  await choose(page, "結果", "全部");
  await expect(page).toHaveURL(/#\/audit\/hosts\?days=1$/);
  await expect(rows(page).filter({ hasText: "api.anthropic.com" }).first()).toBeVisible();
  // 點卡片的其他地方：沒有篩選結果
  await page.goto("/#/audit");
  await page.getByRole("link", { name: "套件請求" }).click();
  await expect(page).toHaveURL(/#\/audit\/packages\?days=1$/);
});

test("稽核：只列這種紀錄有的結果；再點一次分頁回到預設", async ({ page }) => {
  await login(page);
  for (const [tab, options] of [["tools", ["全部", "失敗"]], ["hosts", ["全部", "封鎖"]], ["packages", ["全部", "拒絕", "失敗"]]] as const) {
    await page.goto(`/#/audit/${tab}`);
    await page.getByRole("combobox", { name: "結果" }).click();
    await expect(page.getByRole("listbox").getByRole("option")).toHaveText([...options]);
    await page.keyboard.press("Escape");
  }
  await page.goto("/#/audit/rejected");
  await expect(rows(page).first()).toBeVisible();
  await expect(page.getByRole("combobox", { name: "結果" })).toHaveCount(0);

  await page.goto("/#/audit/tools");
  await choose(page, "Agent", "main");
  await choose(page, "結果", "失敗");
  await page.getByPlaceholder("關鍵字").fill("git");
  await page.getByPlaceholder("關鍵字").press("Enter");
  await expect(page).toHaveURL(/#\/audit\/tools\?q=git&agent=main&outcome=failed$/);
  await page.getByRole("tab", { name: "Tool" }).or(page.getByRole("link", { name: "Tool", exact: true })).first().click();
  await expect(page).toHaveURL(/#\/audit\/tools$/);
  await expect(page.getByPlaceholder("關鍵字")).toHaveValue("");
  await expect(page.getByRole("combobox", { name: "結果" })).toContainText("全部");
});

test("稽核看全部主機：輸入關鍵字後重新整理仍看全部", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/audit/tools");
  await expect(page.getByRole("columnheader", { name: "主機" })).toHaveCount(1);
  await page.getByPlaceholder("關鍵字").fill("git");
  await page.getByPlaceholder("關鍵字").press("Enter");
  await choose(page, "結果", "失敗");
  await expect(page).toHaveURL(/#\/audit\/tools\?q=git&all=1&outcome=failed$/);
  await page.reload();
  await expect(page.getByRole("columnheader", { name: "主機" })).toHaveCount(1);
  // 每台都篩選
  const tags = rows(page).locator(".host-tag");
  await expect(tags.filter({ hasText: "build-box" }).first()).toBeVisible();
  await expect(rows(page).filter({ hasText: "ok" })).toHaveCount(0);
});

test("log：等級與關鍵字只找已載入的行，沒有符合時寫明", async ({ page }) => {
  await login(page);
  await page.goto("/#/audit/daemon");
  const log = page.getByRole("region", { name: "Daemon log" });
  await expect(log.locator("tbody tr")).toHaveCount(40);
  await log.getByPlaceholder("關鍵字").fill("line 12");
  await expect(log.locator("tbody tr")).toHaveCount(1);
  await expect(page).toHaveURL(/#\/audit\/daemon\?q=line%2012$/);
  await choose(page, "等級", "error");
  await expect(log).toContainText("沒有符合的行，只找已載入的 40 行");
  await page.reload();
  await expect(log).toContainText("只找已載入的 40 行");
  // 按鈕沒有被截掉
  const clear = log.getByRole("button", { name: "清除篩選" });
  await clear.click({ position: { x: 8, y: (await clear.boundingBox())!.height - 4 } });
  await expect(log.locator("tbody tr")).toHaveCount(40);
  await expect(page).toHaveURL(/#\/audit\/daemon$/);
});

test("任務：依 Agent 篩選，含指派給它的；寫進網址，開任務後還在", async ({ page }) => {
  await login(page);
  const asked = page.waitForRequest((r) => /\/api\/tasks\?status=all&q=&agent=main$/.test(r.url()));
  await page.goto("/#/tasks?status=all&agent=main");
  await asked;
  await expect(page.getByRole("combobox", { name: "Agent" })).toContainText("main");
  const list = page.locator("table.grid tbody tr");
  await expect(list.first()).toBeVisible();
  const n = await list.count();
  await choose(page, "Agent", "全部");
  await expect(page).toHaveURL(/#\/tasks\?status=all$/);
  await expect.poll(() => list.count()).toBeGreaterThan(n);
});

test("已處理：依決定者篩選，回到待辦時清除", async ({ page }) => {
  await page.route("**/api/stream", (r) => r.abort());
  const by = ["user", "auto", "agent:main", null];
  await page.route("**/api/approvals?status=all", async (r) => {
    const list = (await (await r.fetch({ headers: { ...r.request().headers(), "sec-fetch-site": "same-origin" } })).json()) as object[];
    await r.fulfill({ json: by.map((decided_by, i) => ({ ...list[0], id: 900 + i, status: "approved", decided_by })) });
  });
  await login(page);
  await page.goto("/#/approvals?status=done");
  const list = page.getByRole("group", { name: "已處理" }).locator("> *");
  await expect(list).toHaveCount(4);
  for (const [name, code] of [["你", "user"], ["權限模式", "auto"], ["主對話", "agent"]] as const) {
    await choose(page, "決定者", name);
    await expect(list).toHaveCount(1);
    await expect(page).toHaveURL(new RegExp(`#/approvals\\?status=done&by=${code}$`));
  }
  await page.getByRole("button", { name: "回到待辦" }).click();
  await expect(page).toHaveURL(/#\/approvals$/);
  await expect(page.getByRole("combobox", { name: "決定者" })).toHaveCount(0);
});

test("流程：超過 5 筆執行才有狀態的篩選，開執行後還在", async ({ page }) => {
  await page.route("**/api/stream", (r) => r.abort());
  let n = 5;
  await page.route("**/api/flows", (r) => {
    const status = ["done", "failed", "running"];
    return r.fulfill({ json: { flows: [], runs: Array.from({ length: n }, (_, i) => ({ id: i + 1, flow: 1, name: "審查", text: `執行 ${i + 1}`, status: status[i % 3], updated_ms: Date.now() - i * 60_000, created_ms: Date.now() - i * 60_000 })) } });
  });
  await login(page);
  await page.goto("/#/flows");
  const nav = page.getByRole("navigation", { name: "流程與執行" });
  await expect(nav.getByRole("link")).toHaveCount(5);
  await expect(nav.getByRole("combobox", { name: "狀態" })).toHaveCount(0);
  n = 7;
  await page.reload();
  await expect(nav.getByRole("link")).toHaveCount(7);
  await choose(page, "狀態", "失敗");
  await expect(nav.getByRole("link")).toHaveCount(2);
  await expect(page).toHaveURL(/#\/flows\?status=failed$/);
  await nav.getByRole("link").first().click();
  await expect(page).toHaveURL(/#\/flows\/run-2\?status=failed$/);
  await expect(nav.getByRole("link")).toHaveCount(2);
});

test("全部對話、用量：篩選寫進網址，點導覽回到預設；Agent 頁連到它的用量", async ({ page }) => {
  await login(page);
  await page.goto("/#/chats");
  await page.getByPlaceholder("搜尋標題").fill("修");
  await expect(page).toHaveURL(/#\/chats\?q=%E4%BF%AE$/);
  await page.reload();
  await expect(page.getByPlaceholder("搜尋標題")).toHaveValue("修");

  await page.goto("/#/usage?range=7d&agent=dev");
  await expect(page.getByRole("button", { name: "7 天", exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator(".us-tile").filter({ hasText: "Sessions" }).locator(".us-v")).toHaveText("1");
  await page.goto("/#/usage");
  await expect(page.locator(".us-tile").filter({ hasText: "Sessions" }).locator(".us-v")).toHaveText("2");

  await page.goto("/#/agents/main?section=usage");
  await page.getByRole("link", { name: "看用量分析" }).click();
  await expect(page).toHaveURL(/#\/usage\?range=7d&agent=main$/);
});

test("手機寬度：稽核的結果留在外面，其他收進篩選；log 不水平捲動", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await login(page);
  await page.goto("/#/audit/tools?agent=main&outcome=failed");
  await expect(page.getByRole("combobox", { name: "結果" })).toBeVisible();
  await expect(page.getByRole("combobox", { name: "Agent" })).toBeHidden();
  await expect(page.getByRole("button", { name: "篩選 (1)" })).toBeVisible();
  await page.goto("/#/audit/daemon");
  await expect(page.getByPlaceholder("關鍵字")).toBeVisible();
  await expect(page.getByRole("combobox", { name: "等級" })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBe(0);
});
