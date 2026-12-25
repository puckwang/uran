// 套用設定與重啟 (docs/web/README.md「套用設定」) 的 E2E。假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { type APIRequestContext, expect, type Page, test } from "@playwright/test";
import { track } from "./settle";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

/** 改假伺服器的重啟狀態，回傳收到的動作 */
const set = async (request: APIRequestContext, v: object = {}) => ((await (await request.get(`/__e2e/restart?set=${encodeURIComponent(JSON.stringify(v))}`)).json()) as { acts: string[] }).acts;

test.beforeEach(({ page }) => track(page));
test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("沒有要套用的設定時不顯示；有回合時可等待、取消、立即重啟", async ({ page, request }) => {
  await login(page);
  await page.goto("/#/system");
  const bar = page.getByRole("region", { name: "套用並重啟" });
  await expect(page.getByRole("heading", { name: "系統" }).first()).toBeVisible();
  await expect(bar).toHaveCount(0);

  await set(request, { needed: true, restart: true, turns: 2, services: true });
  await page.goto("/#/settings/general");
  await expect(bar).toContainText("有設定要重啟才會生效");
  await bar.getByRole("button", { name: "套用並重啟" }).click();
  const dialog = page.getByRole("dialog", { name: "套用並重啟" });
  await expect(dialog).toContainText("有 2 個回合在執行");
  await expect(dialog).toContainText("WebUI 要重新登入");
  await dialog.getByRole("button", { name: "取消" }).click();
  expect(await set(request)).toEqual([]);

  await bar.getByRole("button", { name: "套用並重啟" }).click();
  await dialog.getByRole("button", { name: "等回合結束後重啟" }).click();
  await expect(bar).toContainText("等 2 個執行中的回合結束後重啟，期間不開始新的回合");
  await bar.getByRole("button", { name: "取消重啟" }).click();
  await expect(bar.getByRole("button", { name: "套用並重啟" })).toBeVisible();

  await bar.getByRole("button", { name: "套用並重啟" }).click();
  await dialog.getByRole("button", { name: "立即重啟，中斷 2 個回合" }).click();
  await expect(bar).toContainText("重啟中");
  expect(await set(request)).toEqual(["wait", "cancel", "now"]);

  // 對話框開著時重啟開始 (例如回合剛好結束)：完成後不會再跳出來
  await set(request, { phase: "waiting" });
  await bar.getByRole("button", { name: "立即重啟" }).click({ timeout: 15_000 });
  await expect(dialog).toBeVisible();
  await set(request, { phase: "running" });
  await expect(bar).toContainText("重啟中", { timeout: 15_000 });

  // 完成後提示；失敗時留著橫幅並寫原因
  await set(request, { needed: false, turns: 0, phase: "idle", last: { at_ms: Date.now(), auto: false, error: null } });
  await expect(page.getByText("已重啟。設定已生效")).toBeVisible({ timeout: 15_000 });
  await expect(bar).toHaveCount(0);
  await expect(dialog).toHaveCount(0);
  await set(request, { needed: true, last: { at_ms: Date.now(), auto: false, error: "`uran start` failed (exit status: 1); see the daemon log" } });
  await expect(bar).toContainText("上次套用失敗：uran start 執行失敗", { timeout: 15_000 });
});

test("uran 已換成新版：說明要重啟，確認時列出會換版", async ({ page, request }) => {
  await login(page);
  await set(request, { needed: true, updated: true, restart: true, turns: 1, services: true });
  await page.goto("/#/system");
  const bar = page.getByRole("region", { name: "套用並重啟" });
  await expect(bar).toContainText("uran 已更新，重啟後才會換成新版");
  await bar.getByRole("button", { name: "套用並重啟" }).click();
  const dialog = page.getByRole("dialog", { name: "套用並重啟" });
  await expect(dialog).toContainText("會換成新版的 uran");
  await dialog.getByRole("button", { name: "等回合結束後重啟" }).click();
  expect(await set(request)).toEqual(["wait"]);
});

test("不必重啟的設定：按下就套用，不問也不中斷回合；會登出時先確認", async ({ page, request }) => {
  await login(page);
  await set(request, { needed: true, turns: 2 });
  await page.goto("/#/system");
  const bar = page.getByRole("region", { name: "套用設定" });
  await expect(bar).toContainText("有設定還沒套用");
  await bar.getByRole("button", { name: "套用", exact: true }).click();
  await expect(bar).toContainText("套用中");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(await set(request)).toEqual(["now"]);
  await set(request, { needed: false, phase: "idle", last: { at_ms: Date.now(), auto: false, error: null } });
  await expect(page.getByText("設定已生效")).toBeVisible({ timeout: 15_000 });
  await expect(page.getByText("已重啟")).toHaveCount(0);
  await expect(bar).toHaveCount(0);

  await set(request, { needed: true, web: true });
  await bar.getByRole("button", { name: "套用", exact: true }).click({ timeout: 15_000 });
  const dialog = page.getByRole("dialog", { name: "套用設定" });
  await expect(dialog).toContainText("要重新登入");
  await expect(dialog).toContainText("執行中的回合不會中斷");
  expect(await set(request)).toEqual(["now"]);
  await dialog.getByRole("button", { name: "套用", exact: true }).click();
  await expect(bar).toContainText("套用中");
  expect(await set(request)).toEqual(["now", "now"]);
});

test("儲存設定立即顯示橫幅，套用完成後消失", async ({ page, request }) => {
  await login(page);
  await page.goto("/#/settings/webui");
  await page.getByLabel("閒置登出 (分鐘)").fill("60");
  await page.locator(".savebar").getByRole("button", { name: "儲存" }).click();
  const hint = page.getByRole("region", { name: "套用設定" });
  // 不必等下一次輪詢
  await expect(hint).toContainText("有設定還沒套用", { timeout: 2_000 });
  await set(request, { needed: true, phase: "running" });
  await expect(hint).toContainText("套用中", { timeout: 15_000 });
  await set(request, { needed: false, phase: "idle", last: { at_ms: Date.now(), auto: true, error: null } });
  await expect(hint).toHaveCount(0, { timeout: 15_000 });
});
