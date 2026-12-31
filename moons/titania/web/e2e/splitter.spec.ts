// 分割的區塊都能調整大小：拖曳、鍵盤、連點兩下還原、重新載入後記住；窄螢幕沒有分隔線

import { expect, test, type Page } from "@playwright/test";
import { track } from "./settle";

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

async function login(page: Page) {
  track(page);
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

const box = async (page: Page, sel: string) => {
  const b = (await page.locator(sel).first().boundingBox())!;
  return { width: Math.round(b.width), height: Math.round(b.height) };
};

/** 拖曳分隔線，回傳區塊前後的大小 */
async function drag(page: Page, name: string, sel: string, dx: number, dy = 0) {
  const side = dy === 0 ? "width" : "height";
  const before = (await box(page, sel))[side];
  const s = (await page.getByRole("separator", { name }).boundingBox())!;
  const [x, y] = [s.x + s.width / 2, s.y + s.height / 2];
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + dx, y + dy, { steps: 4 });
  await page.mouse.up();
  return [before, (await box(page, sel))[side]] as const;
}

test("導覽、待追認、流程面板可以調整寬度", async ({ page, request }) => {
  await login(page);
  const nav = page.getByRole("separator", { name: "導覽的寬度" });
  expect(await drag(page, "導覽的寬度", "#nav", 60)).toEqual([248, 308]);
  await page.reload();
  await expect(nav).toHaveAttribute("aria-valuenow", "308");
  expect((await box(page, "#nav")).width).toBe(308);
  // 最寬 800，內容至少留 640
  await nav.press("End");
  expect((await box(page, "#nav")).width).toBe(640);
  await nav.press("Home");
  expect((await box(page, "#nav")).width).toBe(200);
  await nav.dblclick();
  expect((await box(page, "#nav")).width).toBe(248);

  await request.get("/__e2e/confirmations");
  await page.goto("/#/approvals");
  await page.getByRole("button", { name: "其他追認" }).click();
  const [w, wider] = await drag(page, "追認的寬度", ".cf", -30);
  expect(wider - w).toBe(30);
  // 導覽拉到最寬，內容仍放得下
  await nav.press("End");
  expect((await box(page, "#main")).width).toBeGreaterThanOrEqual(399);
  await nav.dblclick();
  // 收合導覽後沒有導覽的分隔線
  await page.getByRole("button", { name: "收合導覽" }).click();
  await expect(nav).toHaveCount(0);

  await page.getByRole("button", { name: "關閉待追認" }).click();
  await page.goto("/#/flows/1");
  const [p, wide] = await drag(page, "面板的寬度", ".fl-panel", -50);
  expect([p, wide]).toEqual([300, 350]);
  // 窄時上下排列
  await page.setViewportSize({ width: 1000, height: 800 });
  await expect(page.getByRole("separator", { name: "面板的寬度" })).toBeHidden();
});

test("瀏覽器畫面在上方時可以調整高度", async ({ page }) => {
  await login(page);
  const { id } = (await (await page.request.get("/__e2e/images")).json()) as { id: string };
  // 假伺服器的畫面只有 32×20：換成 800×500
  const data = await page.evaluate(() => Object.assign(document.createElement("canvas"), { width: 800, height: 500 }).toDataURL("image/jpeg").split(",")[1]);
  const A = "A".repeat(32);
  const tabs = [{ id: A, url: "http://localhost:3000/", title: "首頁" }];
  await page.route("**/api/chats/browser?*", (route) => route.fulfill({ json: { seq: 5, open: true, tabs, shown: A, picked: false, held: false, holdable: true, width: 800, height: 500, data } }));
  await page.goto(`/#/chats/${id}`);
  await page.getByRole("button", { name: "對話操作" }).click();
  await page.getByRole("menuitemcheckbox", { name: "瀏覽器畫面" }).click();
  await page.getByRole("button", { name: "移到對話上方" }).click();
  const sep = page.getByRole("separator", { name: "瀏覽器畫面的高度" });
  await expect(sep).toHaveAttribute("aria-orientation", "horizontal");
  expect(await drag(page, "瀏覽器畫面的高度", ".ch-browser-v img", 0, -100)).toEqual([360, 260]);
  await sep.press("ArrowDown");
  expect((await box(page, ".ch-browser-v img")).height).toBe(276);
  // 圖片不會放大：最高 500
  await sep.press("End");
  expect((await box(page, ".ch-browser-v img")).height).toBe(500);
  await sep.dblclick();
  expect((await box(page, ".ch-browser-v img")).height).toBe(360);
  await page.setViewportSize({ width: 390, height: 800 });
  await expect(page.getByRole("separator")).toHaveCount(0);
});
