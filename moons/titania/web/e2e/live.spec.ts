// 對話的即時更新停住時會自己恢復，且看得出來 (docs/web/README.md「即時更新」)

import { expect, test, type Page } from "@playwright/test";

const CHAT = "/#/chats/20000000-0000-4000-8000-000000000003";

async function open(page: Page) {
  await page.goto(CHAT);
  const user = page.getByLabel("帳號");
  const text = page.getByText("改好了，測試也過了");
  await expect(user.or(text).first()).toBeVisible();
  if (await user.isVisible()) {
    await user.fill("uran");
    await page.getByLabel("密碼").fill("correct horse battery");
    await page.getByRole("button", { name: "登入" }).click();
  }
  await expect(text).toBeVisible();
}

const say = (page: Page, text: string) => page.request.get(`/__e2e/say?text=${encodeURIComponent(text)}`);
const lost = (page: Page) => page.getByText("與 uran 失去連線");

test.beforeEach(async ({ request }) => {
  await request.get("/__e2e/replies");
});
test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("連線停住但沒有中斷：顯示失去連線，恢復後補上漏掉的訊息", async ({ page }) => {
  test.setTimeout(60_000);
  await open(page);
  await say(page, "停住前");
  await expect(page.getByText("停住前")).toBeVisible();
  await page.request.get("/__e2e/stream-stall?all=1");
  await page.waitForTimeout(500);
  await say(page, "停住時一");
  await say(page, "停住時二");
  await expect(lost(page)).toBeVisible({ timeout: 20_000 });
  await page.request.get("/__e2e/stream-stall?off=1");
  await expect(page.getByText("停住時二")).toBeVisible({ timeout: 25_000 });
  await expect(page.getByText("停住時一")).toBeVisible();
  await expect(lost(page)).toHaveCount(0);
});

test("負責連線的分頁被瀏覽器凍結：另一個分頁的對話照樣更新", async ({ page, context }) => {
  test.setTimeout(90_000);
  await open(page);
  const other = await context.newPage();
  await open(other);
  await say(other, "凍結前");
  await expect(other.getByText("凍結前")).toBeVisible();
  // 瀏覽器只凍結看不到的分頁，測試的分頁都看得到：以佔住主執行緒代替
  const frozen = page.evaluate(() => {
    const until = Date.now() + 40_000;
    while (Date.now() < until);
  });
  await other.waitForTimeout(500);
  await say(other, "凍結後");
  await expect(other.getByText("凍結後")).toBeVisible({ timeout: 25_000 });
  await frozen;
});

test("負責連線的分頁卡住時重新開啟主對話：其他主機的 Thread 照樣列出，三個入口都打得開", async ({ page, context }) => {
  test.setTimeout(120_000);
  await open(page);
  const { main } = (await (await page.request.get("/__e2e/coordinator")).json()) as { main: string };
  await page.request.get("/__e2e/hosts?set=build-box&far=1");
  const frozen = page.evaluate(() => {
    const until = Date.now() + 40_000;
    while (Date.now() < until);
  });
  const other = await context.newPage();
  await other.goto(`/#/chats/${main}`);
  const title = "在 build-box 跑整合測試";
  const board = other.getByRole("complementary", { name: "Thread", exact: true });
  const far = board.getByRole("listitem").filter({ hasText: title });
  await expect(far).toHaveCount(1, { timeout: 25_000 });
  await expect(board.getByText("連不上")).toHaveCount(0);
  // 側欄收起再打開
  await other.getByRole("button", { name: "收起側欄" }).click();
  await other.locator("#main").getByRole("button", { name: /Thread/ }).first().click();
  await expect(far).toHaveCount(1);
  // 右側面板
  await far.getByRole("link").first().click();
  await expect(other.getByRole("link", { name: "全部 Thread" })).toBeVisible();
  await other.getByRole("link", { name: "全部 Thread" }).click();
  await expect(far).toHaveCount(1);
  // 左側清單
  await other.getByRole("navigation").getByRole("link", { name: /build-box.*第 1 層 Thread/ }).first().click();
  await expect(other).toHaveURL(/build-box/);
  await frozen;
});
