// 時間圖表的 E2E：每一格的數值 (滑鼠、鍵盤、觸控) 與時間軸 (docs/web/components.md「圖表」)

import { expect, test, type Locator, type Page } from "@playwright/test";
import { settle, track } from "./settle";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

const tip = (page: Page) => page.locator(".ct-tip");
const chart = (page: Page, name: RegExp) => page.getByRole("slider", { name }).first();
const STAMP = /\d\d\/\d\d \d\d:\d\d/;

async function hover(page: Page, c: Locator, part: number) {
  await c.scrollIntoViewIfNeeded();
  const b = (await c.boundingBox())!;
  await page.mouse.move(b.x + b.width * part, b.y + b.height / 2);
}

/** 提示完整在視窗內 */
async function inView(page: Page) {
  const b = (await tip(page).boundingBox())!;
  const v = page.viewportSize()!;
  expect(b.x).toBeGreaterThanOrEqual(0);
  expect(b.x + b.width).toBeLessThanOrEqual(v.width);
  expect(b.y).toBeGreaterThanOrEqual(0);
  expect(b.y + b.height).toBeLessThanOrEqual(v.height);
}

test.beforeEach(async ({ page, request }) => {
  await request.get("/__e2e/reset");
  track(page);
});

test.use({ actionTimeout: 5000 });

for (const scheme of ["light", "dark"] as const) {
  test(`用量趨勢 (${scheme})：滑鼠移過看那一格的時間與數值，移開收起；時間軸有多個刻度`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await login(page);
    await page.goto("/#/usage");
    const c = chart(page, /^趨勢/);
    await hover(page, c, 0.7);
    await expect(tip(page)).toContainText(STAMP);
    for (const s of ["cache read", "cache write", "output", "input", "Cache hit"]) await expect(tip(page)).toContainText(s);
    await inView(page);
    expect(await c.locator("text").count()).toBeGreaterThan(7);
    await page.screenshot({ path: `test-results/charts-usage-${scheme}.png` });
    const before = await tip(page).textContent();
    await hover(page, c, 0.98);
    await expect(tip(page)).not.toHaveText(before!);
    await inView(page);
    await page.mouse.move(1, 1);
    await expect(tip(page)).toHaveCount(0);
  });

  test(`總覽 (${scheme})：任務趨勢、活動條、系統的趨勢`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await login(page);
    await page.goto("/#/");
    await settle(page);
    await hover(page, chart(page, /^任務趨勢/), 0.5);
    await expect(tip(page)).toContainText(STAMP);
    await expect(tip(page)).toContainText("完成");
    await inView(page);
    await page.screenshot({ path: `test-results/charts-overview-${scheme}.png` });
    await hover(page, chart(page, /的活動/), 0.5);
    await expect(tip(page)).toContainText(/活動|等待核准|tool 失敗/);
    await inView(page);
    // 系統：先移到那一列，再移進卡片裡的趨勢
    const row = page.locator(".ov-meter").first();
    await row.hover();
    const spark = row.getByRole("slider");
    await expect(spark).toBeVisible();
    const s = (await spark.boundingBox())!;
    await page.mouse.move(s.x + s.width * 0.6, s.y + s.height / 2, { steps: 20 });
    await expect(tip(page)).toContainText("CPU");
    await expect(tip(page)).toContainText(STAMP);
    await inView(page);
    await page.screenshot({ path: `test-results/charts-system-${scheme}.png` });
  });
}

test("對話用量：鍵盤左右鍵逐一看，Esc 先收提示再關對話框；標出那次呼叫的大結果", async ({ page, request }) => {
  const { main } = (await (await request.get("/__e2e/coordinator")).json()) as { main: string };
  await login(page);
  await page.goto(`/#/chats/${main}`);
  await page.locator("#main").getByRole("button", { name: "對話操作" }).last().click();
  await page.getByRole("menuitem", { name: "對話用量" }).click();
  const dialog = page.getByRole("dialog", { name: "對話用量" });
  const c = dialog.getByRole("slider");
  await expect(c).toBeVisible();
  await page.keyboard.press("Tab");
  while (!(await c.evaluate((e) => e === document.activeElement))) await page.keyboard.press("Tab");
  await expect(tip(page)).toBeVisible();
  await expect(c).toHaveAttribute("aria-valuenow", "90");
  await page.keyboard.press("ArrowLeft");
  await expect(c).toHaveAttribute("aria-valuenow", "89");
  await expect(c).toHaveAttribute("aria-valuetext", /context 330k、output 2k/);
  await page.keyboard.press("Home");
  for (let i = 0; i < 40; i++) await page.keyboard.press("ArrowRight");
  await expect(c).toHaveAttribute("aria-valuenow", "41");
  await expect(tip(page)).toContainText("● Read 的結果");
  await expect(tip(page)).toContainText("38k 字元");
  await inView(page);
  await page.screenshot({ path: "test-results/charts-chat.png" });
  await page.keyboard.press("Escape");
  await expect(tip(page)).toHaveCount(0);
  await expect(dialog).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
});

test("側邊面板裡的圖：Esc 先收提示，面板還在；Alt+方向鍵留給瀏覽器", async ({ page }) => {
  await login(page);
  await page.goto("/#/");
  await settle(page);
  await page.locator(".ov-col-strip").first().scrollIntoViewIfNeeded();
  await page.locator("tr").filter({ has: page.locator("td.ov-col-strip") }).first().locator("td b").first().click();
  const blade = page.getByRole("complementary", { name: "詳細" });
  const c = blade.getByRole("slider").first();
  await expect(c).toBeVisible();
  await expect(c).toHaveAttribute("aria-label", /的活動 \(共 \d+ 格\)：有活動 \d+/);
  await hover(page, c, 0.5);
  await expect(tip(page)).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(tip(page)).toHaveCount(0);
  await expect(c).toBeVisible();
  const now = await c.getAttribute("aria-valuenow");
  await c.focus();
  await c.evaluate((e) => e.addEventListener("keydown", (k) => ((window as unknown as { __p: boolean }).__p = k.defaultPrevented)));
  await c.dispatchEvent("keydown", { key: "ArrowLeft", altKey: true, bubbles: true, cancelable: true });
  expect(await page.evaluate(() => (window as unknown as { __p: boolean }).__p)).toBe(false);
  await expect(c).toHaveAttribute("aria-valuenow", now!);
});

test.describe("觸控", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });
  test("點一下看數值，放開後留著，點別處收起", async ({ page }) => {
    await login(page);
    await page.goto("/#/usage");
    const c = chart(page, /^趨勢/);
    await c.scrollIntoViewIfNeeded();
    const b = (await c.boundingBox())!;
    await page.touchscreen.tap(b.x + b.width * 0.7, b.y + 60);
    await expect(tip(page)).toContainText(STAMP);
    await inView(page);
    await page.screenshot({ path: "test-results/charts-phone.png" });
    const before = await tip(page).textContent();
    await page.touchscreen.tap(b.x + b.width * 0.8, b.y + 60);
    await expect(tip(page)).not.toHaveText(before!);
    await page.getByRole("heading", { name: "用量分析" }).tap();
    await expect(tip(page)).toHaveCount(0);
  });
  test("點 Agent 清單裡的活動條只看數值，不開側邊面板", async ({ page }) => {
    await login(page);
    await page.goto("/#/");
    await settle(page);
    const c = page.locator("td.ov-col-strip").getByRole("slider").first();
    await c.scrollIntoViewIfNeeded();
    await c.tap();
    await expect(tip(page)).toContainText(STAMP);
    await expect(page.locator(".blade .ov-strip")).toHaveCount(0);
  });
});
