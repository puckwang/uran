// 環境頁的「Agent 的 Secret」：新增、修改、移除；值不顯示

import { expect, test } from "@playwright/test";
import { track } from "./settle";

test.beforeEach(({ page }) => track(page));

test.afterAll(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("新增、修改、移除 Secret", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  await page.goto("/#/environments/default?section=secrets");
  const sec = page.getByRole("region", { name: "Agent 的 Secret", exact: true });
  await expect(sec).toContainText("沒有 Secret");
  await sec.getByRole("button", { name: "新增 Secret" }).click();
  const dlg = page.getByRole("dialog", { name: "新增 Agent 的 Secret" });
  const [name, value, about] = [dlg.getByLabel("名稱"), dlg.getByLabel("值", { exact: true }), dlg.getByRole("textbox", { name: "說明" })];
  await expect(name).toBeFocused();
  await expect(dlg).toContainText("Agent 讀得到值");

  // 空白送出：每欄的錯誤，焦點到第一個有問題的欄位
  await dlg.getByRole("button", { name: "新增" }).click();
  await expect(dlg.getByRole("alert")).toHaveCount(2);
  await expect(name).toBeFocused();
  await expect(value).toHaveAttribute("type", "password");

  // 系統在用的名稱：core 拒絕，輸入的內容還在
  await name.fill("PATH");
  await value.fill("sntrys-0123456789");
  await about.fill("查 Sentry 的錯誤，唯讀");
  await dlg.getByRole("button", { name: "新增" }).click();
  await expect(dlg).toContainText("請換一個");

  await name.fill("GITLAB_TOKEN");
  await expect(dlg).toContainText("不經過 uran 的核准與秘密掃描");
  await name.fill("SENTRY_TOKEN");
  await expect(dlg).not.toContainText("不經過 uran 的核准");
  await page.screenshot({ path: "test-results/envsecrets-dialog.png" });
  await dlg.getByRole("button", { name: "新增" }).click();
  await expect(dlg).toBeHidden();
  const row = sec.getByRole("row").filter({ hasText: "SENTRY_TOKEN" });
  await expect(row).toContainText("查 Sentry 的錯誤，唯讀");
  await expect(sec).toContainText("下一個回合生效");
  expect(await page.content()).not.toContain("sntrys-0123456789");

  // 只改說明：值留空
  await sec.getByRole("button", { name: "修改 SENTRY_TOKEN" }).click();
  const edit = page.getByRole("dialog", { name: "修改 SENTRY_TOKEN" });
  await expect(edit.getByLabel("新的值")).toHaveValue("");
  await edit.getByRole("textbox", { name: "說明" }).fill("唯讀");
  await edit.getByRole("button", { name: "儲存" }).click();
  await expect(edit).toBeHidden();
  await expect(row).toContainText("唯讀");

  // 手機寬度：不超出畫面
  await sec.scrollIntoViewIfNeeded();
  await page.screenshot({ path: "test-results/envsecrets-wide.png" });
  await page.setViewportSize({ width: 390, height: 800 });
  await sec.getByRole("button", { name: "移除 SENTRY_TOKEN" }).scrollIntoViewIfNeeded();
  expect(await sec.locator(".tablewrap").evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
  await page.screenshot({ path: "test-results/envsecrets-narrow.png" });

  await sec.getByRole("button", { name: "移除 SENTRY_TOKEN" }).click();
  const ask = page.getByRole("dialog", { name: "移除 Agent 的 Secret" });
  await expect(ask).toContainText("撤銷");
  await ask.getByRole("button", { name: "移除" }).click();
  await expect(sec).toContainText("沒有 Secret");
  expect(errors).toEqual([]);
});
