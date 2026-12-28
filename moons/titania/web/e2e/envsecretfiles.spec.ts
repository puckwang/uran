// 環境頁的「機密檔案」：新增、選擇要遮蔽的值、更換、移除；內容不顯示

import { expect, test } from "@playwright/test";
import { track } from "./settle";

test.beforeEach(({ page }) => track(page));

test.afterAll(async ({ request }) => {
  await request.get("/__e2e/reset");
});

declare const Buffer: { from(s: string): never };
const file = (name: string, text: string) => ({ name, mimeType: "text/plain", buffer: Buffer.from(text) });

test("新增、修改、移除機密檔案", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  await page.goto("/#/environments/default?section=secrets");
  const sec = page.getByRole("region", { name: "機密檔案", exact: true });
  await expect(sec).toContainText("沒有檔案");
  await sec.getByRole("button", { name: "新增檔案" }).click();
  const dlg = page.getByRole("dialog", { name: "新增機密檔案" });
  const [pick, name] = [dlg.getByRole("button", { name: "選擇檔案" }), dlg.getByRole("textbox", { name: "檔名" })];
  await expect(dlg).toContainText("Agent 讀得到整份內容");

  // 空白送出：每欄的錯誤，焦點到第一個有問題的欄位
  await dlg.getByRole("button", { name: "新增" }).click();
  await expect(dlg.getByRole("alert")).toHaveCount(2);
  await expect(pick).toBeFocused();

  const input = dlg.locator('input[type="file"]');
  await input.setInputFiles(file("big.json", "x".repeat(64 * 1024 + 1)));
  await expect(dlg).toContainText("檔案最大 64 KiB");
  await input.setInputFiles(file(".env", "NODE_ENV=production\nDB_PASSWORD=hunter2-0123456789\nPIN_KEY=1234\nAPI_TOKEN=glpat-0123456789\n"));
  await expect(name).toHaveValue("app.env");
  await expect(dlg).toContainText("不經過 uran 的核准與秘密掃描");
  const box = (key: string) => dlg.getByRole("checkbox", { name: key });
  await expect(box("DB_PASSWORD")).toBeChecked();
  await expect(box("NODE_ENV")).not.toBeChecked();
  await expect(box("PIN_KEY")).toBeDisabled();
  await expect(dlg).toContainText("太短，無法遮蔽");
  await dlg.getByRole("textbox", { name: "說明" }).fill("後端的設定，放在 api/.env");
  await box("API_TOKEN").uncheck();
  await page.screenshot({ path: "test-results/envsecretfiles-dialog.png" });
  await dlg.getByRole("button", { name: "新增" }).click();
  await expect(dlg).toBeHidden();
  const row = sec.getByRole("row").filter({ hasText: "/secrets/app.env" });
  await expect(row).toContainText("後端的設定，放在 api/.env");
  await expect(page.getByText("已儲存 app.env，Agent 現在就讀得到")).toBeVisible();
  expect(await page.content()).not.toMatch(/hunter2|glpat-0123/);

  // 不選檔案：只改勾選，之前的選擇還在；換檔案後同名的 key 沿用
  await sec.getByRole("button", { name: "修改 app.env" }).click();
  const edit = page.getByRole("dialog", { name: "修改 app.env" });
  const mine = (key: string) => edit.getByRole("checkbox", { name: key });
  await expect(mine("API_TOKEN")).not.toBeChecked();
  await mine("NODE_ENV").check();
  await edit.locator('input[type="file"]').setInputFiles(file("new.env", "NODE_ENV=staging-1\nAPI_TOKEN=glpat-0123456789\n"));
  await expect(mine("DB_PASSWORD")).toHaveCount(0);
  await expect(mine("NODE_ENV")).toBeChecked();
  await expect(mine("API_TOKEN")).not.toBeChecked();
  await edit.getByRole("button", { name: "儲存" }).click();
  await expect(edit).toBeHidden();

  // 手機寬度：不超出畫面
  await sec.scrollIntoViewIfNeeded();
  await page.screenshot({ path: "test-results/envsecretfiles-wide.png" });
  await page.setViewportSize({ width: 390, height: 800 });
  await sec.getByRole("button", { name: "移除 app.env" }).scrollIntoViewIfNeeded();
  expect(await sec.locator(".tablewrap").evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
  await page.screenshot({ path: "test-results/envsecretfiles-narrow.png" });

  await sec.getByRole("button", { name: "移除 app.env" }).click();
  const ask = page.getByRole("dialog", { name: "移除機密檔案" });
  await expect(ask).toContainText("撤銷");
  await ask.getByRole("button", { name: "移除" }).click();
  await expect(sec).toContainText("沒有檔案");
  expect(errors).toEqual([]);
});
