// 對話頁的側欄、停止與送出、Thread 的回報、不存在的檔案 (docs/web/chats.md)

import { expect, test, type Page } from "@playwright/test";

const MAIN = "00000000-0000-4000-8000-000000000001";
const RUNNING = "/#/chats/00000000-0000-4000-8000-000000000002";

async function guard(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if (m.type() === "error" && !/status of 40[09]/.test(m.text())) errors.push(m.text());
  });
  await page.addInitScript(() => {
    document.addEventListener("securitypolicyviolation", (e) => {
      (window as unknown as { __v: string[] }).__v = [...((window as unknown as { __v?: string[] }).__v ?? []), e.effectiveDirective];
    });
  });
  return async () => {
    expect(await page.evaluate(() => (window as unknown as { __v?: string[] }).__v ?? [])).toEqual([]);
    expect(errors).toEqual([]);
    expect(await page.locator("main [style], dialog [style]").count()).toBe(0);
  };
}

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

test.beforeEach(async ({ page, request }) => {
  await page.setViewportSize({ width: 1400, height: 900 });
  await request.get("/__e2e/coordinator");
  await login(page);
});
test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
  await request.get("/__e2e/lost");
});

test("側欄：分頁用方向鍵切換；收起後記得", async ({ page, request }) => {
  const done = await guard(page);
  await request.get("/__e2e/jobs?set=1");
  await page.goto(`/#/chats/${MAIN}`);
  const side = page.locator("#ch-side");
  const thread = side.getByRole("tab", { name: /^Thread/ });
  const jobs = side.getByRole("tab", { name: /^背景/ });
  await expect(jobs).toBeVisible();
  await expect(thread).toHaveAttribute("aria-selected", "true");
  await expect(side.getByRole("tab")).toHaveCount(2);
  await thread.focus();
  await page.keyboard.press("ArrowRight");
  await expect(jobs).toBeFocused();
  await expect(side.getByRole("tabpanel")).toContainText("dev-server");
  await page.keyboard.press("Home");
  await expect(thread).toBeFocused();
  await expect(side.getByRole("complementary", { name: "Thread" })).toBeVisible();

  await side.getByRole("button", { name: "收起側欄" }).click();
  await expect(side).toHaveCount(0);
  const open = page.getByRole("button", { name: /^打開側欄：Thread \d+、背景 2，有等你處理的$/ });
  await expect(open).toBeFocused();
  await page.reload();
  await expect(open).toBeVisible();
  await open.click();
  await expect(thread).toBeFocused();
  await done();
});

test("側欄：手機上蓋滿對話，Esc 或「回到對話」關閉；標題列一行、⋯ 選單不超出畫面", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 800 });
  await page.goto(`/#/chats/${MAIN}`);
  const open = page.getByRole("button", { name: /^打開側欄/ });
  await open.click();
  const side = page.locator("#ch-side");
  expect(Math.round((await side.boundingBox())!.width)).toBe(390);
  // 蓋住的對話不能用鍵盤走到
  expect(await page.locator(".ch-main").first().evaluate((e) => (e as HTMLElement).inert)).toBe(true);
  await page.keyboard.press("Escape");
  await expect(side).toHaveCount(0);
  await expect(open).toBeFocused();
  await open.click();
  await side.getByRole("button", { name: "回到對話" }).click();
  await expect(side).toHaveCount(0);

  const head = page.locator(".ch-head").first();
  expect((await head.boundingBox())!.height).toBeLessThan(80);
  expect(await head.evaluate((e) => e.scrollWidth - e.clientWidth)).toBeLessThanOrEqual(0);
  await head.getByRole("button", { name: "對話操作" }).click();
  await expect(page.getByRole("menu")).toBeInViewport({ ratio: 1 });
});

test("執行中：空白時送出的位置是停止，有文字時是送出；連點送出不會停掉；「⋯」裡也有停止", async ({ page }) => {
  await page.goto(RUNNING);
  const form = page.locator(".cmp");
  const box = page.getByRole("textbox", { name: "下一句" });
  const stop = form.getByRole("button", { name: "停止" });
  const send = form.getByRole("button", { name: "送出" });
  await expect(stop).toBeVisible();
  await expect(send).toHaveCount(0);
  await expect(page.locator(".ch-head").getByRole("button", { name: "停止" })).toHaveCount(0);
  await box.fill("順便更新文件");
  await expect(stop).toHaveCount(0);
  await expect(send).toBeEnabled();
  await page.locator(".ch-head").getByRole("button", { name: "對話操作" }).click();
  await expect(page.getByRole("menuitem", { name: "停止", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");

  const stopped: string[] = [];
  page.on("request", (r) => r.url().endsWith("/api/chats/stop") && stopped.push(r.url()));
  const at = (await send.boundingBox())!;
  await page.mouse.dblclick(at.x + at.width / 2, at.y + at.height / 2);
  await expect(box).toHaveValue("");
  expect(stopped).toEqual([]);
  // 過了一會才換成停止，按了才停
  await expect(stop).toBeVisible();
  await stop.click();
  // 任務的對話先確認
  await page.getByRole("dialog", { name: "停止回合" }).getByRole("button", { name: "停止", exact: true }).click();
  await expect.poll(() => stopped.length).toBe(1);
});

test("Thread 的回報：讀不到那段 Thread 時，用通知帶的標題與 Agent；以前的通知沒有帶", async ({ page, request }) => {
  await request.get(`/__e2e/say?kind=notice&text=${encodeURIComponent("thread:99999999-0000-4000-8000-000000000001:idle\nby:auto-1:修 <b>逾時</b>\n> 改好了\nthread:99999999-0000-4000-8000-000000000002:failed")}`);
  await page.goto(`/#/chats/${MAIN}`);
  const cards = page.locator(".rp");
  const told = cards.filter({ hasText: "改好了" });
  await expect(told.locator(".rp-t")).toHaveText("修 <b>逾時</b>");
  await expect(told.locator(".rp-h")).toContainText("auto-1");
  await expect(told.locator(".rp-h")).toContainText("回合結束");
  await expect(cards.last().locator(".rp-t")).toHaveText("Thread");
  await expect(cards.last().locator(".rp-h")).toContainText("失敗");
});

test("檔案不存在：照原文、不能點，滑過有說明；回合結束後再查一次", async ({ page, request }) => {
  await request.get(`/__e2e/say?text=${encodeURIComponent("紀錄在 `tmp/lost-export.txt`，設定在 `config/app.conf`，程式在 `src/a.ts`")}`);
  const asked = page.waitForRequest("**/api/chats/files");
  await page.goto(`/#/chats/${MAIN}`);
  expect((await asked).postDataJSON()).toMatchObject({ id: MAIN, paths: expect.arrayContaining(["tmp/lost-export.txt", "src/a.ts"]) });
  const log = page.getByRole("log", { name: "訊息" });
  const gone = log.locator(".fp-gone");
  await expect(gone).toHaveText("tmp/lost-export.txt");
  await expect(log.getByRole("button", { name: "開啟 tmp/lost-export.txt" })).toHaveCount(0);
  // 不確定的 (看不到的位置) 照舊可以點
  await expect(log.getByRole("button", { name: "開啟 config/app.conf" })).toBeVisible();
  await expect(log.getByRole("button", { name: "開啟 src/a.ts" })).toBeVisible();
  await gone.hover();
  await expect(page.locator(".fp-tip")).toContainText("找不到這個檔案");

  await request.get("/__e2e/lost?back=1");
  await page.getByRole("textbox", { name: "下一句" }).fill("重新產生");
  await page.getByRole("textbox", { name: "下一句" }).press("Enter");
  await expect(log.getByRole("button", { name: "開啟 tmp/lost-export.txt" })).toBeVisible({ timeout: 15_000 });
  await expect(gone).toHaveCount(0);
});

test("Agent 打開瀏覽器：不搶走正在看的分頁，只加點；自己看過又關掉的也一樣", async ({ page, request }) => {
  await page.goto(`/#/chats/${MAIN}`);
  const side = page.locator("#ch-side");
  const thread = side.getByRole("tab", { name: /^Thread/ });
  const browser = side.getByRole("tab", { name: /^瀏覽器/ });
  await expect(thread).toBeVisible();
  await page.getByRole("button", { name: "對話操作" }).click();
  await page.getByRole("menuitemcheckbox", { name: "瀏覽器畫面" }).click();
  await expect(browser).toHaveAttribute("aria-selected", "true");
  await side.getByRole("button", { name: "關閉瀏覽器畫面" }).click();
  await expect(browser).toHaveCount(0);
  await expect(thread).toHaveAttribute("aria-selected", "true");
  await request.get("/__e2e/show-browser");
  await expect(browser).toHaveAccessibleName("瀏覽器，有新的畫面");
  await expect(thread).toHaveAttribute("aria-selected", "true");
  await browser.click();
  await expect(side.getByRole("region", { name: "瀏覽器畫面" })).toBeVisible();
  await expect(browser).toHaveAccessibleName("瀏覽器");
});

test("側欄很窄、視窗很矮：標題列不超出，Thread 清單自己捲動", async ({ page, request }) => {
  await request.get("/__e2e/jobs?set=1");
  await page.addInitScript(() => localStorage.setItem("uran.chats.side", "320"));
  await page.goto(`/#/chats/${MAIN}?side=00000000-0000-4000-8000-000000000002`);
  await page.reload();
  const head = page.locator("#ch-side .ch-head");
  await expect(head.locator(".ch-title")).toBeVisible();
  expect((await head.locator(".ch-title").boundingBox())!.width).toBeGreaterThanOrEqual(80);
  expect(await head.evaluate((e) => e.scrollWidth - e.clientWidth)).toBeLessThanOrEqual(0);
  await page.goto(`/#/chats/${MAIN}`);
  await page.setViewportSize({ width: 1400, height: 420 });
  const side = page.locator("#ch-side");
  await expect(side.getByRole("complementary", { name: "Thread" })).toBeVisible();
  const [a, b] = await page.evaluate(() => ["#ch-side", ".ch-main"].map((s) => document.querySelector(s)!.getBoundingClientRect().height));
  expect(Math.abs(a! - b!)).toBeLessThanOrEqual(1);
  expect(await page.locator(".co-board").evaluate((e) => e.scrollHeight > e.clientHeight)).toBe(true);
});

test("寬螢幕：左右側欄可以拉得很寬，對話仍留得下可讀的寬度", async ({ page }) => {
  await page.setViewportSize({ width: 2200, height: 900 });
  await page.goto(`/#/chats/${MAIN}`);
  const nav = page.getByRole("separator", { name: "導覽的寬度" });
  const side = page.getByRole("separator", { name: "側欄的寬度" });
  await nav.press("End");
  await side.press("End");
  const width = async (sel: string) => Math.round((await page.locator(sel).first().boundingBox())!.width);
  expect(await width("#nav")).toBe(800);
  expect(await width("#ch-side")).toBeGreaterThan(960);
  expect(await width(".ch-main")).toBeGreaterThanOrEqual(360);
  // 視窗變窄：兩邊讓出位置
  await page.setViewportSize({ width: 1280, height: 900 });
  await expect.poll(() => width(".ch-main")).toBeGreaterThanOrEqual(280);
  expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBe(0);
});
