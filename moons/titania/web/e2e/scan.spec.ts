// 設定 → 內容掃描的 E2E：新增、試一段文字、修改、暫停、移除，與檢查哪些地方的開關。
// 假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Page } from "@playwright/test";
import { track } from "./settle";

async function open(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  await page.goto("/#/settings/scan");
  await expect(row(page, "我的 Email")).toContainText("擋下");
}

const row = (page: Page, text: string) => page.getByRole("table", { name: "掃描規則" }).locator("tbody tr").filter({ hasText: text });

async function choose(page: Page, name: string, option: string) {
  await page.getByRole("combobox", { name, exact: true }).click();
  await page.getByRole("option", { name: option, exact: true }).click();
}

test.beforeEach(async ({ page, request }) => {
  await request.get("/__e2e/reset");
  track(page);
});

test.afterAll(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("新增：缺的欄位先提示；試一段文字標出命中；執行並通知顯示後果", async ({ page }) => {
  const saved: unknown[] = [];
  page.on("request", (r) => {
    if (r.url().endsWith("/tool-scan/save")) saved.push(r.postDataJSON());
  });
  await open(page);
  await page.getByRole("button", { name: "新增規則" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "新增", exact: true }).click();
  await expect(dialog.getByRole("alert")).toHaveText(["請輸入名稱", "請輸入要找的文字"]);
  await dialog.locator('[name="scan_name"]').fill("我的 Email");
  await dialog.locator('[name="scan_pattern"]').fill("boss@example.com");
  await dialog.getByRole("button", { name: "新增", exact: true }).click();
  await expect(dialog.getByRole("alert")).toHaveText("已有「我的 Email」，請換一個名稱");
  await dialog.locator('[name="scan_name"]').fill("主管");
  await dialog.locator('[name="scan_text"]').fill("寄給 Boss@example.com。");
  await dialog.getByRole("button", { name: "試試看" }).click();
  await expect(dialog.getByRole("status")).toContainText("命中 1 處");
  await expect(dialog.locator("mark")).toHaveText("Boss@example.com");
  await choose(page, "命中時", "執行並通知");
  await expect(dialog).toContainText("內容會照常送出，之後才通知你");
  await dialog.getByText("範圍與例外").click();
  await dialog.getByRole("checkbox", { name: "main", exact: true }).check();
  await dialog.getByRole("checkbox", { name: "和這一頁的設定相同" }).uncheck();
  await dialog.getByRole("checkbox", { name: "開網頁與搜尋" }).uncheck();
  await dialog.locator('[name="scan_except"]').fill("noreply@example.com\n");
  await dialog.getByRole("button", { name: "新增", exact: true }).click();
  await expect(page.getByText("已新增 主管")).toBeVisible();
  await expect(row(page, "主管")).toContainText("main；只查指令、指令用到的檔案、MCP Server、寫到 GitLab 與 GitHub；1 個例外");
  expect(saved).toEqual([
    { old: null, rule: { name: "主管", pattern: "boss@example.com", regex: false, action: "notify", agents: ["main"], except: ["noreply@example.com"], tools: ["commands", "scripts", "mcp", "posts"], paused: false } },
  ]);
});

test("修改、暫停、恢復與移除", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "修改 手機號碼" }).click();
  const dialog = page.getByRole("dialog");
  // 有設範圍的規則直接展開
  await expect(dialog.getByRole("checkbox", { name: "main", exact: true })).toBeChecked();
  await dialog.locator('[name="scan_pattern"]').fill("(?=09)");
  await dialog.getByRole("button", { name: "儲存" }).click();
  await expect(dialog).toContainText("Regex 寫法不對");
  await dialog.locator('[name="scan_pattern"]').fill("09[0-9]{8}");
  await dialog.locator('[name="scan_name"]').fill("手機");
  await dialog.getByRole("button", { name: "儲存" }).click();
  await expect(row(page, "手機")).toContainText("09[0-9]{8}");
  await expect(row(page, "手機號碼")).toHaveCount(0);
  await page.getByRole("button", { name: "暫停 我的 Email" }).click();
  await expect(row(page, "我的 Email")).toContainText("已暫停");
  await page.getByRole("button", { name: "恢復 我的 Email" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "恢復" }).click();
  await expect(row(page, "我的 Email")).toContainText("使用中");
  for (const n of ["我的 Email", "手機"]) {
    await page.getByRole("button", { name: `移除 ${n}` }).click();
    await page.getByRole("dialog").getByRole("button", { name: "移除" }).click();
  }
  await expect(page.getByText("沒有規則，現在什麼都不查")).toBeVisible();
});

test("檢查哪些地方：關掉時顯示後果；手機寬度不超出", async ({ page }) => {
  await open(page);
  const web = page.getByRole("switch", { name: "開網頁與搜尋" });
  await expect(web).toHaveAttribute("aria-checked", "true");
  await expect(page.getByRole("switch", { name: "寫入檔案" })).toHaveAttribute("aria-checked", "false");
  await web.click();
  await expect(page.getByText("寫在網址或搜尋關鍵字裡時不會發現")).toBeVisible();
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  await page.getByRole("button", { name: "新增規則" }).click();
  await expect(page.getByRole("dialog").locator('[name="scan_pattern"]')).toBeVisible();
});
