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
