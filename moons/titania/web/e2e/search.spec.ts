// 頂列的搜尋 (docs/web/screens.md#搜尋)

import { expect, test, type Page } from "@playwright/test";

const reset = async ({ request }: { request: { get: (u: string) => Promise<unknown> } }) => {
  await request.get("/__e2e/reset");
};
test.beforeEach(reset);
test.afterEach(reset);

async function login(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") errors.push(m.text());
  });
  await page.request.get("/__e2e/coordinator");
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  const dialog = page.getByRole("dialog", { name: "搜尋" });
  const button = page.getByRole("banner").getByRole("button", { name: "搜尋" });
  // 讀到設定後才有，快捷鍵也是
  await expect(button).toBeVisible();
  return { dialog, box: dialog.getByRole("combobox", { name: "搜尋" }), button, done: () => expect(errors).toEqual([]) };
}

test("Ctrl+K 開關；打字找對話，Enter 開啟；Esc 回到原本的按鈕", async ({ page }) => {
  const { dialog, box, button, done } = await login(page);
  await page.keyboard.press("Control+k");
  await expect(box).toBeFocused();
  await expect(dialog.getByRole("group", { name: "最近的對話" }).getByRole("option")).not.toHaveCount(0);
  await expect(dialog.getByRole("group", { name: "頁面" }).getByRole("option", { name: "任務", exact: true })).toBeVisible();
  await page.keyboard.press("Control+k");
  await expect(dialog).toBeHidden();
  await button.click();
  await box.fill("修登入");
  const first = dialog.getByRole("option").first();
  await expect(first).toContainText("修登入 30 分鐘就逾時");
  await expect(first).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Enter");
  await expect(dialog).toBeHidden();
  await expect(page).toHaveURL(/#\/chats\/[0-9a-f-]{36}$/);
  await button.click();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await expect(button).toBeFocused();
  await done();
});

test("找設定：連到那一列並標出；上下鍵移動；找不到時說明", async ({ page }) => {
  const { dialog, box, done } = await login(page);
  await page.keyboard.press("Control+k");
  await box.fill("閒置");
  const options = dialog.getByRole("option");
  await expect(options.nth(1)).toBeVisible();
  await page.keyboard.press("ArrowDown");
  await expect(options.nth(1)).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("ArrowUp");
  await expect(options.nth(0)).toHaveAttribute("aria-selected", "true");
  await box.fill("web.step_reminder");
  await expect(options).toHaveCount(1);
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/#\/settings\/webui\?key=web\.step_reminder$/);
  const row = page.locator(".frow.seek");
  await expect(row).toContainText("提醒更新步驟");
  await expect(row).toBeInViewport();
  await page.keyboard.press("Control+k");
  await box.fill("zzz 沒有這個");
  await expect(dialog.getByText("找不到符合的項目")).toBeVisible();
  await expect(options).toHaveCount(0);
  await done();
});

test("修改中的設定不受影響；再選同一項會再捲過去", async ({ page }) => {
  const { dialog, box } = await login(page);
  await page.goto("/#/settings/webui");
  const toggle = page.locator(".frow", { has: page.getByText("建議回答", { exact: true }) }).getByRole("switch");
  await toggle.click();
  await expect(toggle).not.toBeChecked();
  const seek = async () => {
    await page.keyboard.press("Control+k");
    await box.fill("web.port");
    await page.keyboard.press("Enter");
    await expect(dialog).toBeHidden();
    await expect(page.locator(".frow.seek")).toBeInViewport();
  };
  await seek();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(toggle).not.toBeChecked();
  await page.getByText("Session", { exact: true }).first().scrollIntoViewIfNeeded();
  await page.setViewportSize({ width: 1280, height: 400 });
  await page.getByText("憑證", { exact: true }).scrollIntoViewIfNeeded();
  await expect(page.locator(".frow.seek")).not.toBeInViewport();
  await seek();
});

test("任務也以 Agent 找；選字的 Enter 不開啟；選取文字拖到外面不關閉，按外面關閉", async ({ page }) => {
  const { dialog, box } = await login(page);
  await page.keyboard.press("Control+k");
  await box.fill("登入 main");
  const tasks = dialog.getByRole("group", { name: "任務" }).getByRole("option");
  await expect(tasks.first()).toContainText("修正登入流程");
  await box.evaluate((e) => e.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", keyCode: 229, bubbles: true, cancelable: true })));
  await expect(dialog).toBeVisible();
  const b = (await box.boundingBox())!;
  await page.mouse.move(b.x + 60, b.y + 10);
  await page.mouse.down();
  await page.mouse.move(20, b.y + 10);
  await page.mouse.up();
  await expect(dialog).toBeVisible();
  await expect(box).toHaveValue("登入 main");
  await page.mouse.click(20, 400);
  await expect(dialog).toBeHidden();
});

test("找 Artifact：在原本的頁上打開 Modal；開著時快捷鍵不疊上去；新分頁的連結是清單", async ({ page }) => {
  // 頁面的網域不能連外，瀏覽器會在 console 記下擋掉的連線，所以不檢查 console
  const { dialog, box, button } = await login(page);
  await page.request.post("/__e2e/artifact", { data: { id: "a0000000-0000-4000-8000-000000000001", title: "匯出頁提案", files: { "index.html": "<h1>匯出</h1>" } } });
  const at = page.url();
  await button.click();
  await box.fill("匯出頁提案");
  const one = dialog.getByRole("group", { name: "Artifacts" }).getByRole("option");
  await expect(one).toHaveAttribute("href", "#/artifacts");
  await expect(one).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Enter");
  await expect(dialog).toBeHidden();
  const modal = page.getByRole("dialog", { name: "Artifact" });
  await expect(modal.getByRole("heading", { name: "匯出頁提案" })).toBeVisible();
  expect(page.url()).toBe(at);
  await page.keyboard.press("Control+k");
  await expect(dialog).toBeHidden();
  await modal.locator(".ar-close").click();
  await expect(modal).toBeHidden();
  await expect(button).toBeFocused();
});

test("其他對話框開著時快捷鍵不疊上去", async ({ page }) => {
  const { dialog } = await login(page);
  await page.goto("/#/settings/network");
  await page.getByRole("button", { name: "新增", exact: true }).click();
  await expect(page.getByRole("dialog", { name: "新增網域" })).toBeVisible();
  await page.keyboard.press("Control+k");
  await expect(dialog).toBeHidden();
  await expect(page.getByRole("dialog", { name: "新增網域" })).toBeVisible();
});

test("在設定關閉後，頂列不顯示，快捷鍵沒有作用", async ({ page }) => {
  const { dialog, button } = await login(page);
  await page.goto("/#/settings/webui?key=web.search");
  const row = page.locator(".frow", { has: page.getByText("頂列的搜尋", { exact: true }) });
  await row.getByRole("switch").click();
  await page.getByRole("button", { name: "儲存" }).click();
  await expect(button).toHaveCount(0);
  await page.keyboard.press("Control+k");
  await page.waitForTimeout(200);
  await expect(dialog).toBeHidden();
});

test("手機：頂列放得下，對話框占滿畫面", async ({ page }) => {
  for (const width of [390, 360, 320]) {
    await page.setViewportSize({ width, height: 740 });
    if (width === 390) await login(page);
    await expect(page.getByRole("banner").getByRole("button", { name: "搜尋" })).toBeVisible();
    expect(await page.evaluate(() => [document.querySelector(".hdr")!.scrollWidth <= innerWidth, document.documentElement.scrollWidth <= innerWidth]), String(width)).toEqual([true, true]);
  }
  const dialog = page.getByRole("dialog", { name: "搜尋" });
  await page.getByRole("banner").getByRole("button", { name: "搜尋" }).click();
  expect((await dialog.boundingBox())!.width).toBe(320);
  await dialog.getByRole("button", { name: "關閉" }).click();
  await expect(dialog).toBeHidden();
});
