// 總覽：不屬於任務的待核准、環境側邊欄的容器狀態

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

test("總覽的待核准：不屬於任務的到核准頁", async ({ page, request }) => {
  await request.get("/__e2e/approvals?more=1");
  await login(page);
  const row = page.locator(".ov-aplist li").filter({ hasText: "uran/ci" }).first();
  await expect(row.getByRole("link")).toHaveAttribute("href", "#/approvals");
  await row.getByRole("link").click();
  await expect(page).toHaveURL(/#\/approvals$/);
});

test("看板與總覽的核准只有一行：內容先看全文才能核准，拒絕直接送出", async ({ page }) => {
  const text = `main wants to comment on group/app!42: 開頭${"長".repeat(1500)}結尾`;
  const at = (min: number) => new Date(Date.now() + min * 60_000).toISOString();
  // 推播會帶假伺服器自己的資料
  await page.route("**/api/stream**", (r) => r.abort());
  await page.route(/\/api\/approvals(\?|$)/, (r) => r.fulfill({ json: [{ id: 70, action: "gitlab comment", agent: "main", task_id: 12, summary: text, status: "pending", created: at(-1), expires: at(60) }] }));
  await page.route("**/api/approvals/70/text", (r) => r.fulfill({ json: { id: 70, status: "pending", summary: text, text: null } }));
  const posts: string[] = [];
  await page.route(/\/api\/approvals\/70\/(approve|deny)$/, (r) => {
    posts.push(new URL(r.request().url()).pathname.split("/").at(-1)!);
    return r.fulfill({ json: {} });
  });
  await login(page);
  const dlg = page.getByRole("dialog", { name: "看全文後核准" });
  for (const at of [page.locator(".bd-tk-btns").first(), page.locator(".ov-aplist .ov-row").first()]) {
    await at.getByRole("button", { name: "核准" }).click();
    await expect(dlg.getByLabel("留言", { exact: true })).toContainText("結尾");
    await page.keyboard.press("Escape");
    await expect(dlg).toBeHidden();
  }
  expect(posts).toEqual([]);
  await page.locator(".bd-tk-btns").first().getByRole("button", { name: "核准" }).click();
  await dlg.getByRole("button", { name: "核准", exact: true }).click();
  await expect(dlg).toBeHidden();
  expect(posts).toEqual(["approve"]);
  await page.locator(".ov-aplist .ov-row").first().getByRole("button", { name: "拒絕" }).click();
  await expect.poll(() => posts).toEqual(["approve", "deny"]);
});

test("總覽的環境側邊欄：系統資料還沒讀到時不寫容器「未建立」；讀到後狀態為中文", async ({ page }) => {
  let hold = true;
  // 即時更新停用，改由直接讀取
  await page.route("**/api/stream**", (r) => r.abort());
  await page.route(/\/api\/system(\?|$)/, (r) => (hold ? r.abort() : r.fallback()));
  await login(page);
  const env = page.getByRole("button", { name: "default", exact: true }).first();
  await env.click();
  const state = page.locator(".blade .ov-dl dd").first();
  await expect(state).toHaveText(/讀取/);
  hold = false;
  await page.reload();
  await env.click();
  await expect(state).toHaveText("執行中");
});
