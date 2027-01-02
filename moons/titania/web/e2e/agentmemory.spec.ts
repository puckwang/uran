// Agent 頁的「記憶」：查詢、標出太大的、修改、刪除。假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Page } from "@playwright/test";
import { settle, track } from "./settle";

const part = (page: Page) => page.getByRole("region", { name: "記憶", exact: true });
const row = (page: Page, file: string) => part(page).getByRole("listitem").filter({ has: page.getByRole("button", { name: `刪除 ${file}` }) });
const names = (page: Page) => part(page).locator(".am-name .mono");

async function open(page: Page, set = "") {
  await page.request.get(`/__e2e/agent-memory${set}`);
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  await page.goto("/#/agents/main?section=basic");
  await page.getByRole("navigation", { name: "Agent 的區塊" }).getByRole("link", { name: "記憶" }).click();
  await expect(names(page).first()).toBeVisible();
}

test.beforeEach(async ({ page, request }) => {
  await request.get("/__e2e/reset");
  track(page);
});
test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("目錄在最前面，太大的接著並標出來；目錄超過上限時寫出後果", async ({ page }) => {
  await open(page);
  await expect(names(page)).toHaveText(["MEMORY.md", "old-dump.md", "api-conventions.md", "package-manager.md", "testing.md"]);
  await expect(part(page).getByText("太大", { exact: true })).toHaveCount(2);
  await expect(row(page, "MEMORY.md")).toContainText("5 / 200 行");
  await expect(row(page, "api-conventions.md")).toContainText("412 行");
  await expect(part(page)).not.toContainText("後面的 Agent 看不到");
  await page.request.get("/__e2e/agent-memory?index=230");
  await page.getByRole("button", { name: "重新整理" }).click();
  await expect(row(page, "MEMORY.md")).toContainText("只會載入前 200 行或 25 KiB，後面的 Agent 看不到");
});

test("搜尋檔名與內容，列出找到的那一行；清掉後列出全部", async ({ page }) => {
  await open(page);
  const box = part(page).getByRole("searchbox");
  await box.fill("REDIS");
  await expect(names(page)).toHaveText(["MEMORY.md", "testing.md"]);
  await expect(row(page, "testing.md")).toContainText("第 3 行：`docker compose up -d redis`");
  await box.fill("沒有這個");
  await expect(part(page)).toContainText("找不到符合的記憶");
  await box.fill("");
  await expect(names(page)).toHaveCount(5);
});

test("修改：大小跟著變，可以接著存；收合與搜尋都留著草稿", async ({ page }) => {
  await open(page);
  await row(page, "api-conventions.md").getByRole("button", { expanded: false }).click();
  const area = part(page).getByRole("textbox", { name: "api-conventions.md" });
  const save = part(page).getByRole("button", { name: "儲存", exact: true });
  await expect(save).toBeDisabled();
  await area.fill("- 精簡後\n");
  await expect(row(page, "api-conventions.md").locator(".am-size")).toHaveText("1 行 · 12 B");
  await part(page).getByRole("searchbox").fill("redis");
  await expect(names(page)).toHaveCount(2);
  await part(page).getByRole("searchbox").fill("");
  await expect(area).toHaveValue("- 精簡後\n");
  await expect(row(page, "api-conventions.md")).toContainText("未儲存");
  await save.click();
  await expect(save).toBeDisabled();
  await expect(part(page).getByText("太大", { exact: true })).toHaveCount(1);
  await area.fill("- 再改\n");
  await save.click();
  await expect(save).toBeDisabled();
  await expect(part(page).getByRole("alert")).toHaveCount(0);
});

test("Agent 同時改過：不蓋掉，草稿留著，放棄後讀到最新的；檔案不見時也看得到草稿", async ({ page }) => {
  await open(page);
  await row(page, "testing.md").getByRole("button", { expanded: false }).click();
  const area = part(page).getByRole("textbox", { name: "testing.md" });
  await area.fill("我改的");
  await page.request.get("/__e2e/agent-memory?set=testing.md&text=agent");
  await part(page).getByRole("button", { name: "儲存", exact: true }).click();
  await expect(part(page).getByRole("alert")).toContainText("這份記憶剛才被改過");
  await expect(area).toHaveValue("我改的");
  await part(page).getByRole("button", { name: "放棄修改" }).click();
  await expect(area).toHaveValue("agent");
  await area.fill("又改");
  await page.request.get("/__e2e/agent-memory?set=testing.md");
  await page.getByRole("button", { name: "重新整理" }).click();
  await expect(part(page)).toContainText("檔案已經不在");
  await expect(area).toHaveValue("又改");
  // 離開前先問
  await page.getByRole("navigation", { name: "主要" }).getByRole("link", { name: "全部對話" }).click();
  await expect(page.getByRole("dialog")).toContainText("放棄 1 項未儲存的變更？");
  await page.getByRole("dialog").getByRole("button", { name: "取消" }).click();
  await part(page).getByRole("button", { name: "放棄修改" }).click();
  await expect(names(page)).toHaveCount(4);
  await expect(part(page)).not.toContainText("檔案已經不在");
});

test("刪除先確認，目錄裡指到它的項目一併移除；讀不到的說明沒有備份", async ({ page }) => {
  await open(page);
  await row(page, "MEMORY.md").getByRole("button", { expanded: false }).click();
  const index = part(page).getByRole("textbox", { name: "MEMORY.md" });
  await expect(index).toHaveValue(/testing\.md/);
  const dialog = page.getByRole("dialog", { name: "刪除記憶" });
  await part(page).getByRole("button", { name: "刪除 testing.md" }).click();
  await expect(dialog).toContainText("~/.uran/backups/memory/main/");
  await dialog.getByRole("button", { name: "取消" }).click();
  await expect(names(page)).toHaveCount(5);
  await part(page).getByRole("button", { name: "刪除 testing.md" }).click();
  await dialog.getByRole("button", { name: "刪除", exact: true }).click();
  await expect(names(page)).toHaveCount(4);
  await expect(index).not.toHaveValue(/testing\.md/);
  await part(page).getByRole("button", { name: "刪除 old-dump.md" }).click();
  await expect(dialog).toContainText("沒有備份");
  await dialog.getByRole("button", { name: "刪除", exact: true }).click();
  await expect(names(page)).toHaveCount(3);
});

test("各寬度都不橫向捲動，刪除鈕在畫面內", async ({ page }) => {
  await open(page, "?index=230");
  await row(page, "api-conventions.md").getByRole("button", { expanded: false }).click();
  await expect(part(page).getByRole("textbox")).toBeVisible();
  for (const width of [390, 768, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    await settle(page);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth), `${width}`).toBeLessThanOrEqual(0);
    const box = (await part(page).getByRole("button", { name: "刪除 api-conventions.md" }).boundingBox())!;
    expect(box.x + box.width, `${width}`).toBeLessThanOrEqual(width);
  }
});

test("請 Agent 整理：先備份再開新對話，寫出太大的檔案；備份不了就不開始；沒有太大的就沒有按鈕", async ({ page }) => {
  await open(page, "?index=230");
  const button = part(page).getByRole("button", { name: "請 Agent 整理", exact: true });
  const started: string[] = [];
  page.on("request", (r) => r.url().endsWith("/api/chats/start") && started.push(r.postData() ?? ""));
  await page.route("**/api/agents/memory/backup", (r) => r.fulfill({ status: 409, json: { error: "cannot back up memory/old-dump.md: larger than 1 bytes" } }));
  await button.click();
  await expect(part(page).getByRole("alert")).toContainText("無法備份 old-dump.md");
  expect(started).toEqual([]);
  await page.unroute("**/api/agents/memory/backup");
  const backup = page.waitForRequest("**/api/agents/memory/backup");
  await button.click();
  expect((await backup).postDataJSON()).toEqual({ name: "main" });
  await expect(page).toHaveURL(/#\/chats\/[0-9a-f-]{36}/);
  expect(started).toHaveLength(1);
  expect(JSON.parse(started[0]!)).toMatchObject({ agent: "main", text: expect.stringContaining("MEMORY.md、old-dump.md、api-conventions.md") });

  await page.goto("/#/agents/main?section=memory");
  for (const f of ["old-dump.md", "api-conventions.md", "MEMORY.md"]) {
    await expect(button).toBeVisible();
    await page.request.get(`/__e2e/agent-memory?set=${f}&text=ok`);
    await page.getByRole("button", { name: "重新整理" }).click();
    await expect(row(page, f)).not.toContainText("太大");
  }
  await expect(button).toHaveCount(0);
});
