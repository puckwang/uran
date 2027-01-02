// Agent 申請套件學習模式 (`request_learn_mode`) 的核准卡片：看得懂影響，核准前再確認一次
import { expect, test } from "@playwright/test";
import { track } from "./settle";

test.beforeEach(async ({ page, request }) => {
  await request.get("/__e2e/reset");
  track(page);
});
test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("學習模式申請：寫明時間與影響，高風險要再確認才送出", async ({ page }) => {
  await page.request.get("/__e2e/approvals?learn=1");
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  await page.goto("/#/approvals");
  const main = page.locator("#main");
  await expect(main.getByText("開啟套件學習模式 15 分鐘")).toBeVisible();
  await expect(main.getByText("核准後到結束前，所有 Agent 都能安裝任何套件，包含惡意的")).toBeVisible();
  await expect(main.getByText("逐一申請太慢")).toBeVisible();
  await main.getByRole("button", { name: /^核准/ }).first().click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("所有 Agent 都能安裝任何套件");
  const sent = page.waitForRequest((r) => r.method() === "POST" && r.url().includes("/approvals"));
  await dialog.getByRole("button", { name: /核准/ }).click();
  expect((await sent).url()).toMatch(/\/approvals\/97\/approve$/);
});
