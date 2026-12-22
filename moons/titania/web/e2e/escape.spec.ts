// Esc 一次只關一層：提示、選單、對話框、側邊面板、抽屜 (docs/web/components.md)

import { expect, test, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("對話框內的 ⓘ：第一次 Esc 只收提示，第二次才關閉對話框", async ({ page }) => {
  await login(page);
  await page.goto("/#/settings/network");
  await page.getByRole("button", { name: "新增", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "新增網域" });
  const domain = dialog.getByRole("textbox", { name: "網域" });
  await domain.fill("example.org");
  await dialog.getByRole("button", { name: "符合的網域" }).focus();
  await expect(dialog.getByRole("tooltip")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(dialog.getByRole("tooltip")).toBeHidden();
  await expect(domain).toHaveValue("example.org");
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
});

test("任務面板：回答打到一半按 Esc 不關閉；焦點離開輸入框後 Esc 才關閉", async ({ page }) => {
  await login(page);
  await page.goto("/#/tasks?id=18");
  const blade = page.getByRole("complementary", { name: "詳細" });
  const answer = blade.getByRole("textbox", { name: "回答" });
  await answer.fill("放進 Q1");
  await page.keyboard.press("Escape");
  await expect(answer).toHaveValue("放進 Q1");
  await blade.locator(".blade-h h2").focus();
  await page.keyboard.press("Escape");
  await expect(blade).toHaveCount(0);
});

test("手機的抽屜：Esc 先關閉裡面的選單與對話框，抽屜留著", async ({ page, request }) => {
  await request.get("/__e2e/archived?n=1");
  await page.setViewportSize({ width: 390, height: 800 });
  await login(page);
  await page.getByRole("button", { name: "開啟導覽" }).click();
  const nav = page.getByRole("navigation", { name: "主要" });
  await nav.getByRole("button", { name: "篩選對話" }).click();
  await expect(nav.getByRole("menu")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(nav.getByRole("menu")).toHaveCount(0);
  await expect(nav).toBeVisible();
  await expect(nav.getByRole("button", { name: "篩選對話" })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(nav).toBeHidden();
});
