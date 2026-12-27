// 對話標題列的背景工作的 E2E (docs/web/chats.md「背景工作」)

import { expect, test, type APIRequestContext, type Page } from "@playwright/test";
import { track } from "./settle";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

/** CSP 違規、頁面錯誤、style 屬性；測試刻意觸發的 400、409 以外不可有 console 錯誤 */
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

test.beforeEach(async ({ page, request }) => {
  await request.get("/__e2e/reset");
  await request.get("/__e2e/coordinator");
  track(page);
});

test.use({ actionTimeout: 5000 });

const dialog = (page: Page) => page.locator(".ch-head").getByRole("dialog");
const jobs = async (request: APIRequestContext, set: string): Promise<string> => (await (await request.get(`/__e2e/jobs?${set}`)).json()).id;

test("對話標題列的背景工作：沒有時不顯示，點開看輸出，可以停止", async ({ page, request }) => {
  const done = await guard(page);
  const id = await jobs(request, "");
  await login(page);
  await page.goto(`/#/chats/${id}`);
  await expect(page.getByRole("button", { name: "對話操作" })).toBeVisible();
  const chip = page.getByRole("button", { name: /在背景執行的指令$/ });
  await expect(chip).toHaveCount(0);

  await jobs(request, "set=1&stuck=52");
  await page.reload();
  await expect(chip).toHaveText("背景 2");
  await chip.click();
  const menu = page.getByRole("dialog", { name: /在背景執行的指令$/ });
  const server = menu.getByRole("group", { name: "dev-server" });
  await expect(server).toContainText("Agent 共用");
  await expect(server).toContainText("1 小時");
  await expect(server).toContainText("npm run dev -- --port 5173");
  // 只有一個 uran-bg 時直接顯示最後幾行，捲在最後
  const log = server.getByLabel("dev-server 的輸出");
  await expect(log).toContainText("http://localhost:5173/");
  await expect(log).not.toContainText("Page0.tsx");
  await server.getByRole("button", { name: "更多輸出" }).click();
  await expect(log).toContainText("Page0.tsx");
  await expect(server.getByRole("button", { name: "更多輸出" })).toHaveCount(0);
  expect(await log.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight)).toBeLessThan(2);
  // 滑鼠移上時仍是紅底 (不被一般按鈕的灰底蓋掉，白字才看得清楚)
  const stop = server.getByRole("button", { name: "停止 dev-server" });
  const red = await stop.evaluate((el) => getComputedStyle(el).backgroundColor);
  await stop.hover();
  await page.waitForTimeout(400);
  expect(await stop.evaluate((el) => getComputedStyle(el).backgroundColor)).toBe(red);
  // 鍵盤：Tab 走得到輸出，方向鍵捲動它
  await log.focus();
  await page.keyboard.press("Home");
  await expect.poll(() => log.evaluate((el) => el.scrollTop)).toBe(0);
  await expect(log).toBeFocused();
  // 更新失敗：清單與輸出留著
  await jobs(request, "set=1&fail=1");
  await expect(dialog(page).getByRole("alert").first()).toContainText("讀不到背景工作", { timeout: 15000 });
  await expect(dialog(page)).toContainText("Page0.tsx");
  await jobs(request, "set=1&stuck=52");
  await dialog(page).getByRole("button", { name: "重試" }).first().click();
  await expect(chip).toHaveText("背景 2");
  for (const width of [1280, 900, 390, 320]) {
    await page.setViewportSize({ width, height: 720 });
    await expect(menu, `${width}`).toBeInViewport({ ratio: 1 });
    expect(await menu.evaluate((el) => el.scrollWidth - el.clientWidth), `${width}`).toBe(0);
  }
  await page.setViewportSize({ width: 1280, height: 720 });

  // 回合的指令沒有輸出；停不了時留著並寫原因
  const command = menu.getByRole("group", { name: /^npm test/ });
  await expect(command.getByRole("button")).toHaveCount(1);
  await command.getByRole("button", { name: /^停止/ }).click();
  await expect(command.getByRole("alert")).toHaveText("停不了，請再試一次");
  await expect(chip).toHaveText("背景 2");
  await server.getByRole("button", { name: "停止 dev-server" }).click();
  await expect(page.getByText("已停止 dev-server")).toBeVisible();
  await expect(server).toHaveCount(0);
  await expect(chip).toHaveText("背景 1");
  await done();
});

test("讀不到背景工作時不顯示成沒有，可以重試", async ({ page, request }) => {
  const id = await jobs(request, "set=1&fail=1");
  await login(page);
  await page.goto(`/#/chats/${id}`);
  const chip = page.getByRole("button", { name: "讀不到背景工作" });
  await expect(chip).toHaveText("背景 ?");
  await chip.press("Enter");
  await page.keyboard.press("Tab");
  await expect(page.getByRole("button", { name: "重試" })).toBeFocused();
  const menu = page.getByRole("dialog", { name: "讀不到背景工作" });
  await expect(menu.getByRole("alert")).toContainText("讀不到背景工作");
  // 恢復後的即時更新會自己收起「重試」：還讀不到時就按，確認有重新讀取
  const retried = page.waitForRequest("**/api/chats/jobs?*");
  await menu.getByRole("button", { name: "重試" }).click();
  await retried;
  await jobs(request, "set=1");
  await expect(page.getByRole("button", { name: /在背景執行的指令$/ })).toHaveText("背景 2");
});
