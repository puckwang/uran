// 自我檢討的 E2E (docs/improve.md)：對話中的核准卡片，與 Agent 頁的檢視、移除。假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Page } from "@playwright/test";
import { settle, track } from "./settle";

async function open(page: Page, hash: string) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  await page.goto(`/${hash}`);
}
const lessons = (page: Page) => page.getByRole("region", { name: "自我檢討" });

test.beforeEach(async ({ page, request }) => {
  await request.get("/__e2e/reset");
  track(page);
});

// 不留給之後的測試
test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("Agent 頁：列出核准過的檢討，確認後才移除，移除最後一則後整塊不顯示", async ({ page }) => {
  await page.request.get("/__e2e/lessons?count=2");
  await open(page, "#/agents/main?section=claude");
  await expect(lessons(page).getByRole("listitem")).toHaveCount(2);
  // Agent 寫的文字照原樣顯示，不當成 HTML
  await expect(lessons(page)).toContainText("<img src=x>");
  await expect(lessons(page).getByRole("note")).toHaveCount(0);
  const remove = async (text: string) => {
    await lessons(page).getByRole("button", { name: `移除 ${text}` }).click();
    await page.getByRole("dialog", { name: "移除這則檢討" }).getByRole("button", { name: "移除", exact: true }).click();
  };
  await lessons(page).getByRole("button", { name: /^移除 修改前/ }).click();
  await page.getByRole("dialog", { name: "移除這則檢討" }).getByRole("button", { name: "取消" }).click();
  await expect(lessons(page).getByRole("listitem")).toHaveCount(2);
  await remove("修改前");
  await expect(lessons(page).getByRole("listitem")).toHaveCount(1);
  await remove("找檔案時");
  await expect(lessons(page)).toHaveCount(0);
});

test("Agent 頁：移除失敗時列出原因，清單不變", async ({ page }) => {
  await page.request.get("/__e2e/lessons?count=1");
  await page.route("**/api/agents/lesson-remove", (r) => r.fulfill({ status: 409, json: { error: "lesson 1 does not exist" } }));
  await open(page, "#/agents/main?section=claude");
  await lessons(page).getByRole("button", { name: /^移除/ }).click();
  await page.getByRole("dialog").getByRole("button", { name: "移除", exact: true }).click();
  await expect(lessons(page).getByRole("alert")).toContainText("這則檢討已經移除了");
  await expect(lessons(page).getByRole("listitem")).toHaveCount(1);
});

test("Agent 頁：很多很長時提醒整理，各寬度都不橫向捲動", async ({ page }) => {
  await page.request.get("/__e2e/lessons?count=25&chars=300");
  await open(page, "#/agents/main?section=claude");
  await expect(lessons(page).getByRole("note")).toContainText("共 7,500 個字");
  for (const width of [390, 768, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    await settle(page);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth), `${width}`).toBeLessThanOrEqual(0);
    const box = (await lessons(page).getByRole("button", { name: /^移除/ }).first().boundingBox())!;
    expect(box.x + box.width, `${width}`).toBeLessThanOrEqual(width);
  }
});

test("對話：檢討以核准卡片提出，看得到全文與原因，核准後收起", async ({ page }) => {
  const { chat } = (await (await page.request.get("/__e2e/approvals?lesson=long")).json()) as { chat: string };
  await open(page, `#/chats/${chat}`);
  const bar = page.locator(".ch-appr");
  await expect(bar).toContainText("自我檢討");
  const card = bar.getByRole("article").filter({ hasText: "以後都照這條檢討做" }).last();
  await expect(card).toContainText("修改前先重讀檔案，一次改完同一個檔案");
  await expect(card).toContainText("同一個檔案改了 4 次都失敗");
  await expect(card).toContainText("增加到 4321 個字");
  await card.getByRole("button", { name: /^核准/ }).click();
  await expect(bar).not.toContainText("自我檢討");
});

test("Agent 頁：整理到 CLAUDE.md 開一段新對話；自我檢討關閉時沒有按鈕", async ({ page }) => {
  await page.request.get("/__e2e/lessons?count=3");
  await open(page, "#/agents/main?section=claude");
  const button = lessons(page).getByRole("button", { name: "整理到 CLAUDE.md", exact: true });
  await page.route("**/api/chats/start", (r) => r.fulfill({ status: 409, json: { error: "agent main does not exist" } }));
  await button.click();
  await expect(lessons(page).getByRole("alert")).toBeVisible();
  await page.unroute("**/api/chats/start");
  const sent = page.waitForRequest("**/api/chats/start");
  await button.click();
  expect((await sent).postDataJSON()).toMatchObject({ agent: "main", text: expect.stringContaining("tidy_lessons") });
  await expect(page).toHaveURL(/#\/chats\/[0-9a-f-]{36}/);

  await page.request.get("/__e2e/lessons?count=3&retro=off");
  await page.goto("/#/agents/main?section=claude");
  await expect(lessons(page).getByRole("listitem")).toHaveCount(3);
  await expect(button).toHaveCount(0);
});

test("對話：整理到 CLAUDE.md 要看過差異才能核准", async ({ page }) => {
  const { chat } = (await (await page.request.get("/__e2e/approvals?tidy=1")).json()) as { chat: string };
  await open(page, `#/chats/${chat}`);
  const bar = page.locator(".ch-appr");
  const card = bar.getByRole("article").filter({ hasText: "把 3 則檢討整理到 CLAUDE.md" }).last();
  await expect(card).toContainText("會刪掉或改寫 CLAUDE.md 原有的 1 行");
  await card.getByRole("button", { name: /^看全文後核准/ }).click();
  const dialog = page.getByRole("dialog", { name: "看全文後核准" });
  await expect(dialog.getByLabel("CLAUDE.md 的差異")).toContainText("- 改完跑測試");
  await expect(dialog.locator(".d-add")).toHaveCount(2);
  await expect(dialog.getByRole("listitem").filter({ hasText: "<img src=x>" })).toBeVisible();
  for (const width of [390, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    await settle(page);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth), `${width}`).toBeLessThanOrEqual(0);
  }
  await dialog.getByRole("button", { name: /^核准/ }).click();
  await expect(bar).not.toContainText("整理到 CLAUDE.md");
});
