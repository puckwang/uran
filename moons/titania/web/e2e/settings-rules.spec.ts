// 設定 → 內建規則的 E2E：逐條與整批調整、放寬前確認、恢復預設。
// 假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Page } from "@playwright/test";
import { settle, track } from "./settle";

async function open(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  await page.goto("/#/settings/rules");
  await expect(page.locator("table.perm-t tbody tr").first()).toContainText("允許新套件");
}

async function choose(page: Page, name: string, option: string) {
  await page.getByRole("combobox", { name, exact: true }).click();
  await page.getByRole("option", { name: option, exact: true }).click();
}

const row = (page: Page, text: string) => page.locator("table.perm-t tbody tr").filter({ hasText: text });

test.beforeEach(async ({ page, request }) => {
  await request.get("/__e2e/reset");
  track(page);
});

test.afterAll(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("逐條調整：放寬先確認，取消不改；收緊直接存；恢復預設", async ({ page }) => {
  const sent: unknown[] = [];
  page.on("request", (r) => {
    if (r.method() === "POST" && r.url().endsWith("/api/settings/permissions")) sent.push(r.postDataJSON());
  });
  await open(page);
  const name = "Bash(git config *)";
  const mode = page.getByRole("combobox", { name: `${name} 的模式` });
  await choose(page, `${name} 的模式`, "執行並通知");
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText(`${name}：拒絕 → 執行並通知`);
  await expect(dialog).toContainText("可能讀到或改掉憑證");
  await dialog.getByRole("button", { name: "取消" }).click();
  await expect(mode).toContainText("拒絕");
  expect(sent).toEqual([]);

  await choose(page, `${name} 的模式`, "執行並通知");
  await page.getByRole("dialog").getByRole("button", { name: "確認放寬" }).click();
  await expect(page.getByText("已儲存 1 項；規則在重建 agent 容器後生效")).toBeVisible();
  await expect(mode).toContainText("執行並通知");
  // 收緊：不確認
  await page.getByRole("button", { name: `${name} 恢復預設 (拒絕)` }).click();
  await expect(mode).toContainText("拒絕");
  expect(sent).toEqual([
    { names: [name], mode: "notify" },
    { names: [name], mode: null },
  ]);
  // 動作沒有「拒絕」
  await page.getByRole("combobox", { name: "允許新套件 的模式" }).click();
  await expect(page.getByRole("listbox").getByRole("option")).toHaveText(["詢問", "執行並通知", "執行，不通知"]);
});

test("篩選分類後整批調整", async ({ page }) => {
  await open(page);
  await choose(page, "分類", "上傳 (curl、wget)");
  await expect(page.locator("table.perm-t tbody tr")).toHaveCount(6);
  await page.getByRole("checkbox", { name: "全選" }).check();
  await choose(page, "選取的改成", "拒絕");
  await page.getByRole("button", { name: "套用" }).click();
  await expect(page.getByText("已儲存 6 項")).toBeVisible();
  await choose(page, "分類", "全部");
  await choose(page, "模式", "改過的");
  await expect(page.locator("table.perm-t tbody tr")).toHaveCount(7);
  await expect(row(page, "Bash(python3 -)")).toContainText("恢復為執行並通知");
});

for (const width of [360, 1280]) {
  test(`${width} px：不左右捲動`, async ({ page }) => {
    await page.setViewportSize({ width, height: 800 });
    await open(page);
    await settle(page);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);
    const over = await page.locator(".tablewrap").evaluate((e) => e.scrollWidth - e.clientWidth);
    expect(over).toBeLessThanOrEqual(0);
  });
}
