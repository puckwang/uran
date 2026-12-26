// 環境頁的「環境元件」：勾選版本、預設版本、crates.io、失敗的顯示、檢查更新、手機寬度。
// 假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Page } from "@playwright/test";
import { settle, track } from "./settle";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

/** CSP 違規、頁面錯誤、alert、style 屬性 (整份文件)；測試刻意觸發的 4xx 以外不可有 console 錯誤 */
async function guard(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if ((m.type() === "error" || m.type() === "warning") && !/status of 40[019]/.test(m.text())) errors.push(m.text());
  });
  page.on("dialog", async (d) => {
    errors.push(`dialog: ${d.message()}`);
    await d.dismiss();
  });
  await page.addInitScript(() => {
    document.addEventListener("securitypolicyviolation", (e) => {
      (window as unknown as { __v: string[] }).__v = [...((window as unknown as { __v?: string[] }).__v ?? []), e.effectiveDirective];
    });
  });
  return async () => {
    expect(await page.evaluate(() => (window as unknown as { __v?: string[] }).__v ?? [])).toEqual([]);
    expect(errors).toEqual([]);
    expect(await page.locator("[style]").count()).toBe(0);
    expect(await page.locator("main img, main script").count()).toBe(0);
  };
}

test.beforeEach(({ page }) => track(page));

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/approvals?reset=1");
  await request.get("/__e2e/reset");
});

test.use({ viewport: { width: 1440, height: 900 } });

const section = (page: Page) => page.getByRole("region", { name: "環境元件" });
const saves = (page: Page) => page.waitForRequest((r) => r.url().endsWith("/api/environments/components/save"));

test("勾選版本：列出版本、預設版本、Rust 才問 crates.io；確認後送出", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/environments/web?section=components");
  const s = section(page);
  const apply = s.getByRole("button", { name: "套用環境元件" });
  await expect(apply).toBeDisabled();
  await s.getByRole("button", { name: "列出 Node.js 的版本" }).click();
  await s.getByRole("checkbox", { name: "Node.js 26" }).check();
  await s.getByRole("checkbox", { name: "Node.js 24" }).check();
  await expect(s.getByRole("checkbox", { name: "Node.js 23" })).toHaveCount(0);
  await s.getByRole("button", { name: "把 Node.js 24 設為預設" }).click();
  // 直接輸入：格式不對時說明，不加入
  const rust = s.getByRole("textbox", { name: "Rust 的其他版本" });
  await rust.fill("stable");
  await rust.press("Enter");
  await expect(s.getByRole("alert")).toContainText("一到三段數字");
  await expect(s.getByRole("checkbox", { name: /crates\.io/ })).toHaveCount(0);
  await rust.fill("1.100");
  await rust.press("Enter");
  await s.getByRole("checkbox", { name: /crates\.io/ }).check();
  await apply.click();
  const dialog = page.getByRole("dialog", { name: "環境元件" });
  await expect(dialog).toContainText("Node.js 24、Node.js 26、Rust 1.100");
  await expect(dialog).toContainText("static.crates.io");
  const req = saves(page);
  await dialog.getByRole("button", { name: "安裝" }).click();
  expect((await req).postDataJSON()).toEqual({ name: "web", from: [], components: ["node@24", "node@26", "rust@1.100"], update: false, crates_io: true, allow_recent: false });
  await expect(apply).toBeDisabled();
  await expect(s.getByRole("checkbox", { name: "Rust 1.100" })).toBeChecked();
  // 已開放 crates.io：不再問
  await expect(s.getByRole("checkbox", { name: /crates\.io/ })).toHaveCount(0);

  // 檢查更新 → 更新
  await s.getByRole("button", { name: "檢查更新" }).click();
  await s.getByRole("button", { name: "更新", exact: true }).click();
  const again = saves(page);
  await page.getByRole("dialog", { name: "環境元件" }).getByRole("button", { name: "更新" }).click();
  expect((await again).postDataJSON()).toMatchObject({ update: true, components: ["node@24", "node@26", "rust@1.100"] });
  // 卡片
  await page.goto("/#/environments");
  await expect(page.locator("#main")).toContainText("Node.js 24、Node.js 26、Rust 1.100");
  await done();
});

test("安裝失敗：顯示原因，清單不變；手機寬度不超出畫面", async ({ page }) => {
  const done = await guard(page);
  await page.setViewportSize({ width: 390, height: 844 });
  await login(page);
  await page.goto("/#/environments/web?section=components");
  const s = section(page);
  const node = s.getByRole("textbox", { name: "Node.js 的其他版本" });
  await node.fill("99");
  await s.getByRole("button", { name: "加入 Node.js 的版本" }).click();
  await s.getByRole("button", { name: "套用環境元件" }).click();
  await page.getByRole("dialog", { name: "環境元件" }).getByRole("button", { name: "安裝" }).click();
  await expect(s.getByRole("alert")).toContainText("沒有安裝 Node.js 99：node@99 拉取失敗");
  await expect(s.getByRole("checkbox", { name: "Node.js 99" })).toHaveCount(0);
  await settle(page);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);
  await done();
});
