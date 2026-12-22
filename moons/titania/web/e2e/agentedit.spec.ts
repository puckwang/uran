// Agent 頁與設定頁的編輯 (docs/web/screens.md)：錯誤看得到、儲存後繼續編輯、未儲存的修改不會不見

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

test("Agent 設定：在其他區塊儲存時，切到出錯的區塊並移到那個欄位", async ({ page }) => {
  await login(page);
  await page.goto("/#/agents/main?section=run");
  const form = page.getByRole("form", { name: "Agent 設定" });
  await form.getByRole("combobox", { name: "模型", exact: true }).click();
  await page.getByRole("option", { name: /^其他/ }).click();
  const model = form.getByRole("textbox", { name: "Model ID" });
  await model.fill("Claude-Opus");
  await page.getByRole("navigation", { name: "Agent 的區塊" }).getByRole("link", { name: "Tool", exact: true }).click();
  await expect(model).toBeHidden();
  await form.getByRole("button", { name: "儲存 Agent 設定" }).click();
  await expect(page).toHaveURL(/section=run$/);
  await expect(model).toBeFocused();
  await expect(form.getByRole("alert")).toBeVisible();
});

test("CLAUDE.md：儲存後馬上接著打字，不誤報檔案被改過，之後還能儲存", async ({ page, request }) => {
  await login(page);
  await page.goto("/#/agents/main?section=claude");
  const area = page.getByRole("textbox", { name: "CLAUDE.md" });
  const save = page.getByRole("button", { name: "儲存 CLAUDE.md" });
  const old = await area.inputValue();
  await area.fill("# 第一版");
  await request.get("/__e2e/delay?method=POST&path=/api/agents/file&ms=400");
  await request.get("/__e2e/delay?method=GET&path=/api/agents/detail&ms=400");
  await save.click();
  await area.fill("# 第一版\n接著打");
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已儲存 CLAUDE.md" })).toBeVisible();
  await expect(area).toHaveValue("# 第一版\n接著打");
  await page.waitForTimeout(700);
  await expect(page.getByText("檔案在你編輯時被改過")).toHaveCount(0);
  await expect(area).toHaveValue("# 第一版\n接著打");
  await request.get("/__e2e/delay?clear=1");
  await save.click();
  await expect(save).toBeDisabled();
  await expect(page.locator("#toasts .toast.bad")).toHaveCount(0);
  await area.fill(old);
  await save.click();
  await expect(save).toBeDisabled();
});

test("未儲存的修改：從導覽、上一頁離開都先確認；換 Agent 的區塊不問；放棄後才換頁", async ({ page }) => {
  await login(page);
  await page.goto("/#/tasks");
  await page.goto("/#/agents/main?section=claude");
  const area = page.getByRole("textbox", { name: "CLAUDE.md" });
  await area.fill("# 還沒存");
  const nav = page.getByRole("navigation", { name: "Agent 的區塊" });
  await nav.getByRole("link", { name: "執行" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await nav.getByRole("link", { name: "CLAUDE.md" }).click();
  await page.getByRole("navigation", { name: "主要" }).getByRole("link", { name: "全部對話" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("放棄 1 項未儲存的變更？");
  await dialog.getByRole("button", { name: "取消" }).click();
  await expect(page).toHaveURL(/agents\/main\?section=claude$/);
  await expect(area).toHaveValue("# 還沒存");
  await page.evaluate(() => {
    location.hash = "/settings/claude/memory";
  });
  await dialog.getByRole("button", { name: "放棄變更" }).click();
  await expect(page).toHaveURL(/settings\/claude\/memory$/);
  // 上一頁回到離開前的頁面 (不停在空的紀錄)
  await page.goBack();
  await expect(page).toHaveURL(/agents\/main\?section=claude$/);
  await expect(area).not.toHaveValue("# 還沒存");

  // Claude 的整頁編輯：上一頁也先確認
  await page.goForward();
  const file = page.getByRole("textbox").last();
  await file.fill("# 全域的草稿");
  await page.goBack();
  await expect(dialog).toContainText("放棄 1 項未儲存的變更？");
  await dialog.getByRole("button", { name: "取消" }).click();
  await expect(page).toHaveURL(/settings\/claude\/memory$/);
  await expect(file).toHaveValue("# 全域的草稿");
  // 重新整理：瀏覽器提醒
  let asked = "";
  page.once("dialog", (d) => {
    asked = d.type();
    void d.accept();
  });
  await page.reload();
  expect(asked).toBe("beforeunload");
});
