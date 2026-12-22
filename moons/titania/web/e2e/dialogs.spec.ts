// 新增與指派的對話框：有內容時關閉先問、送出中關閉不換頁；任務面板的錯誤只屬於那個任務

import { expect, test, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/delay?clear=1");
  await request.get("/__e2e/reset");
});

test("任務面板：任務 A 的錯誤不留到任務 B", async ({ page }) => {
  await login(page);
  await page.goto("/#/tasks?status=all");
  await page.route("**/api/tasks/*/requeue", (r) => r.fulfill({ status: 409, json: { error: "task is busy elsewhere" } }));
  const failed = page.locator("tbody tr", { hasText: "失敗" }).first();
  await failed.getByRole("link").first().click();
  await page.locator(".blade").getByRole("button", { name: "重新排入" }).click();
  await expect(page.locator("#toasts").getByRole("alert")).toContainText("task is busy elsewhere");
  await page.locator("tbody tr").filter({ hasNotText: "失敗" }).first().locator("a.lnk").click();
  await expect(page.locator("#toasts").getByRole("alert")).toHaveCount(0);
});

test("新增任務：有內容時關閉先問；送出中關閉後失敗顯示在訊息列，重開的表單是空的", async ({ page }) => {
  await login(page);
  await page.goto("/#/tasks");
  const add = page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "新增", exact: true });
  await add.click();
  const dlg = page.getByRole("dialog", { name: "新增任務" });
  // 沒有內容：直接關閉
  await page.keyboard.press("Escape");
  await expect(dlg).toHaveCount(0);
  await add.click();
  await dlg.getByLabel("內容").fill("打了一段說明");
  await page.keyboard.press("Escape");
  await page.getByText("放棄這次的修改？").waitFor();
  await page.getByRole("button", { name: "取消" }).last().click();
  await expect(dlg.getByLabel("內容")).toHaveValue("打了一段說明");
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "放棄修改" }).click();
  await expect(dlg).toHaveCount(0);

  await page.route("**/api/tasks", async (r) => {
    if (r.request().method() !== "POST") return r.fallback();
    await new Promise((ok) => setTimeout(ok, 500));
    await r.fulfill({ status: 409, json: { error: "too many requests" } });
  });
  await add.click();
  await dlg.getByLabel("標題").fill("會失敗的任務");
  await dlg.getByRole("button", { name: "新增", exact: true }).click();
  await dlg.getByRole("button", { name: "取消" }).click();
  await expect(page.locator("#toasts").getByRole("alert")).toContainText("新增任務：請求太頻繁");
  await add.click();
  await expect(dlg.getByLabel("標題")).toHaveValue("");
  await expect(dlg.locator(".dialog-b").getByRole("alert")).toHaveCount(0);
});

test("詢問放棄的對話框關閉後馬上再按 Esc：仍然會再問 (前一次的 close 事件晚到)", async ({ page }) => {
  await login(page);
  await page.goto("/#/tasks");
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "新增", exact: true }).click();
  await page.getByRole("dialog", { name: "新增任務" }).getByLabel("內容").fill("一段說明");
  await page.keyboard.press("Escape");
  const discard = page.getByRole("button", { name: "放棄修改" });
  await expect(discard).toBeVisible();
  // close 事件是排入的 task：在同一個 task 內取消再觸發 cancel，讓第二次開啟一定早於它
  await page.evaluate(async () => {
    const [form, ask] = [...document.querySelectorAll<HTMLDialogElement>("dialog[open]")];
    [...ask!.querySelectorAll("button")].find((b) => b.textContent === "取消")!.click();
    for (let i = 0; i < 20 && ask!.open; i++) await Promise.resolve();
    if (ask!.open) throw new Error("the first prompt did not close");
    form!.dispatchEvent(new Event("cancel", { cancelable: true }));
  });
  await page.evaluate(() => new Promise((ok) => setTimeout(ok, 100)));
  await expect(discard).toBeVisible();
  await discard.click();
  await expect(page.locator("dialog[open]")).toHaveCount(0);
});
