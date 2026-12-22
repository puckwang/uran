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

test("有未儲存的修改時按上一頁：取消後瀏覽紀錄不變；放棄後回到上一頁，還能再往下一頁", async ({ page }) => {
  await login(page);
  const hash = (h: string) => page.evaluate((x) => void (location.hash = x), h);
  await hash("/tasks");
  await expect(page.getByRole("heading", { name: "任務", level: 1 })).toBeVisible();
  await hash("/agents/main?section=claude");
  const area = page.getByRole("textbox", { name: "CLAUDE.md" });
  const old = await area.inputValue();
  await area.fill("# 還沒存");
  const dialog = page.getByRole("dialog");
  await page.goBack();
  await dialog.getByRole("button", { name: "取消" }).click();
  await expect(page).toHaveURL(/section=claude$/);
  await expect(area).toHaveValue("# 還沒存");
  // 還原後再按上一頁：到任務，不是跳過它到總覽
  await area.fill(old);
  await page.goBack();
  await expect(page).toHaveURL(/#\/tasks$/);
  await page.goForward();
  await area.fill("# 又改了");
  await page.goBack();
  await dialog.getByRole("button", { name: "放棄變更" }).click();
  await expect(page).toHaveURL(/#\/tasks$/);
  await expect(page.getByRole("heading", { name: "任務", level: 1 })).toBeVisible();
  await page.goForward();
  await expect(page).toHaveURL(/section=claude$/);
  await expect(area).toHaveValue(old);
});

test("設定：取消待確認的變更時，其他未儲存的修改留著", async ({ page }) => {
  await login(page);
  await page.goto("/#/settings/general");
  const ws = page.locator(".frow", { hasText: "Workspace" });
  const engine = page.getByRole("combobox", { name: "容器引擎" });
  await expect(ws.locator(".pend")).toBeVisible();
  await engine.click();
  await page.getByRole("option", { name: "docker" }).click();
  await expect(page.locator(".savebar-n")).toHaveText("1 項變更");
  await ws.getByRole("button", { name: "取消" }).click();
  await expect(ws.locator(".pend")).toHaveCount(0);
  await expect(engine).toHaveText("docker");
  await expect(page.locator(".savebar-n")).toHaveText("1 項變更");
});

test("套件白名單：生態系選了就收起；學習模式的剩餘時間與狀態自動更新", async ({ page, request }) => {
  await login(page);
  await page.goto("/#/settings/packages");
  await page.getByRole("button", { name: "新增", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "新增套件" });
  const eco = dialog.getByRole("combobox", { name: "生態系" });
  await eco.click();
  await page.getByRole("option", { name: "pypi" }).click();
  await expect(eco).toContainText("pypi");
  await expect(page.getByRole("listbox")).toHaveCount(0);
  await dialog.getByRole("button", { name: "取消" }).click();
  await request.get("/__e2e/learn?seconds=6");
  const learn = page.getByRole("region", { name: "學習模式" });
  await expect(learn).toContainText("進行中", { timeout: 10_000 });
  await expect(learn).toContainText("剩餘 3 秒", { timeout: 10_000 });
  await expect(learn).toContainText("已結束，待勾選", { timeout: 10_000 });
  await expect(page.getByRole("button", { name: "檢視學到的套件" })).toBeVisible();
  await request.get("/__e2e/learn?seconds=0");
});

test("設定 → WebUI：session 與登入紀錄讀取失敗時顯示錯誤，不是「沒有資料」", async ({ page }) => {
  await login(page);
  let fail = true;
  await page.route(/\/api\/(sessions|audit\/host\?)/, (r) => (fail ? r.fulfill({ status: 503, json: { error: "busy" } }) : r.continue()));
  await page.goto("/#/settings/webui");
  for (const name of ["Session", "登入紀錄"]) {
    const card = page.getByRole("region", { name, exact: true });
    await expect(card.getByRole("alert")).toContainText("busy");
    await expect(card).not.toContainText("沒有資料");
  }
  fail = false;
  const card = page.getByRole("region", { name: "Session", exact: true });
  await card.getByRole("button", { name: "重試" }).click();
  await expect(card).toContainText("這個瀏覽器");
});

test("放棄變更後，換頁還沒處理就按上一頁：草稿不留下", async ({ page }) => {
  // 比 App 早登記：放棄後處理換頁的 hashchange 時，網址已經回到原頁 (主執行緒忙時馬上按上一頁)
  await page.addInitScript(() => {
    let changes = 0;
    window.addEventListener("hashchange", (e) => {
      if (e.newURL.endsWith("/settings/claude/memory") && ++changes === 2) history.replaceState(null, "", "#/agents/main?section=claude");
    });
  });
  await login(page);
  await page.goto("/#/tasks");
  await page.goto("/#/agents/main?section=claude");
  const area = page.getByRole("textbox", { name: "CLAUDE.md" });
  await area.fill("# 還沒存");
  await page.evaluate(() => {
    location.hash = "/settings/claude/memory";
  });
  await page.getByRole("dialog").getByRole("button", { name: "放棄變更" }).click();
  await expect(page).toHaveURL(/agents\/main\?section=claude$/);
  await expect(area).not.toHaveValue("# 還沒存");
  // 之後的修改仍受保護
  await area.fill("# 又改了");
  await page.getByRole("navigation", { name: "主要" }).getByRole("link", { name: "全部對話" }).click();
  await expect(page.getByRole("dialog")).toContainText("放棄 1 項未儲存的變更？");
});
