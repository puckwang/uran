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

test("等待中的核准上限：提高要先確認 (取消不送出)，降低直接儲存", async ({ page }) => {
  const sent: Record<string, unknown>[] = [];
  page.on("request", (r) => {
    if (r.url().endsWith("/api/agents/save")) sent.push(r.postDataJSON() as Record<string, unknown>);
  });
  await login(page);
  await page.goto("/#/agents/main?section=run");
  const form = page.getByRole("form", { name: "Agent 設定" });
  const pick = async (label: string, option: string) => {
    await form.getByRole("combobox", { name: label, exact: true }).click();
    await page.getByRole("option", { name: option, exact: true }).click();
  };
  // 開關有看得到的名稱
  await expect(form.getByText("記下待追認", { exact: true })).toBeVisible();
  const save = form.getByRole("button", { name: "儲存 Agent 設定" });
  await pick("等待核准上限", "50 筆");
  await save.click();
  const ask = page.getByRole("dialog", { name: "提高等待中的核准上限" });
  await expect(ask).toContainText("等待核准上限 20 → 50 筆");
  await expect(ask).toContainText("這個 Agent 可以同時送出更多請求");
  await ask.getByRole("button", { name: "取消" }).click();
  expect(sent).toHaveLength(0);
  await save.click();
  await ask.getByRole("button", { name: "儲存" }).click();
  await expect(page.locator("#toasts")).toContainText("已儲存");
  expect(sent[0]).toMatchObject({ name: "main", pending_approvals: 50 });
  expect("pending_per_action" in sent[0]!).toBe(false);
  await pick("同一種操作上限", "1 筆");
  await save.click();
  await expect.poll(() => sent.length).toBe(2);
  expect(sent[1]).toMatchObject({ pending_per_action: 1 });
  await expect(ask).toHaveCount(0);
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

test("設定：取消待追認的變更時，其他未儲存的修改留著", async ({ page }) => {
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

test("交接檔案：勾選對象要先確認放寬，收回不用", async ({ page }) => {
  await login(page);
  await page.goto("/#/agents/main?section=tools");
  const form = page.getByRole("form", { name: "Agent 設定" });
  const scope = form.getByRole("group", { name: "另外可以交接檔案給" });
  await expect(scope.getByRole("button", { name: "不行" })).toHaveAttribute("aria-pressed", "true");
  await scope.getByRole("button", { name: "勾選的" }).click();
  await form.getByRole("group", { name: "另外可以交接檔案給的 Agent" }).getByRole("checkbox", { name: "reviewer" }).check();
  const save = form.getByRole("button", { name: "儲存 Agent 設定" });
  await save.click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("讓 main 把檔案交給 reviewer");
  const sent = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await dialog.getByRole("button", { name: "儲存" }).click();
  expect((await sent).postDataJSON()).toMatchObject({ handoff_to: ["reviewer"] });
  await expect(form.getByText("有未儲存的變更")).toHaveCount(0);
  await scope.getByRole("button", { name: "不行" }).click();
  const back = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await save.click();
  expect((await back).postDataJSON()).toMatchObject({ handoff_to: [] });
});

/** 別處 (CLI、Agent 自己) 改了 Agent 的設定 */
async function saveElsewhere(page: Page, patch: Record<string, unknown>) {
  const status = await page.evaluate(async (p) => {
    const headers = { "Content-Type": "application/json", "X-Uran-CSRF": localStorage.getItem("uran.csrf")! };
    const d = (await (await fetch("/api/agents/detail?name=main", { headers })).json()) as Record<string, unknown>;
    const keys = ["name", "environment", "model", "permission_mode", "coordinates", "icon", "parallel", "compact", "compact_tokens", "context_1m", "subagent_model", "read_gate", "disabled_tools"];
    const body = { ...Object.fromEntries(keys.map((k) => [k, d[k]])), ...p };
    return (await fetch("/api/agents/save", { method: "POST", headers, body: JSON.stringify(body) })).status;
  }, patch);
  expect(status).toBe(200);
}

test("Agent 設定：別處改了其他欄位時草稿留著，儲存不蓋掉別處的修改", async ({ page }) => {
  await login(page);
  await page.goto("/#/agents/main?section=tools");
  const form = page.getByRole("form", { name: "Agent 設定" });
  const tool = form.getByRole("checkbox", { name: "WebFetch" });
  await expect(tool).toBeChecked();
  await tool.uncheck();
  await saveElsewhere(page, { model: "haiku" });
  await page.getByRole("button", { name: "重新整理" }).click();
  await page.getByRole("navigation", { name: "Agent 的區塊" }).getByRole("link", { name: "執行" }).click();
  const model = form.getByRole("combobox", { name: "模型", exact: true });
  await expect(model).toContainText("haiku");
  await expect(form.getByText("有未儲存的變更")).toBeVisible();
  // 頁面還沒重新整理時別處又改了：儲存前重讀
  await saveElsewhere(page, { model: "sonnet" });
  const save = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await form.getByRole("button", { name: "儲存 Agent 設定" }).click();
  expect((await save).postDataJSON()).toMatchObject({ model: "sonnet", disabled_tools: ["WebFetch"] });
  await expect(model).toContainText("sonnet");
  await expect(form.getByText("有未儲存的變更")).toHaveCount(0);
});

test("Agent 設定：同一個欄位兩邊都改過時先列出兩邊的值，確認後才蓋掉", async ({ page }) => {
  await login(page);
  await page.goto("/#/agents/main?section=run");
  const form = page.getByRole("form", { name: "Agent 設定" });
  const model = form.getByRole("combobox", { name: "模型", exact: true });
  await model.click();
  await page.getByRole("option", { name: "haiku" }).click();
  await saveElsewhere(page, { model: "sonnet" });
  const saves: unknown[] = [];
  page.on("request", (r) => {
    if (r.url().endsWith("/api/agents/save")) saves.push(r.postDataJSON());
  });
  await form.getByRole("button", { name: "儲存 Agent 設定" }).click();
  const ask = page.getByRole("dialog", { name: "蓋掉別處的修改" });
  await expect(ask).toContainText("目前的值sonnet你的值haiku");
  await ask.getByRole("button", { name: "取消" }).click();
  expect(saves).toEqual([]);
  await expect(form.getByText("「模型」在你編輯時已在別處改過")).toBeVisible();
  await expect(model).toContainText("haiku");
  await form.getByRole("button", { name: "儲存 Agent 設定" }).click();
  await ask.getByRole("button", { name: "蓋掉並儲存" }).click();
  await expect(form.getByText("有未儲存的變更")).toHaveCount(0);
  expect(saves).toHaveLength(1);
  expect(saves[0]).toMatchObject({ model: "haiku" });
});

test("改名：有未儲存的修改時在對話框標示會捨棄", async ({ page }) => {
  await login(page);
  await page.goto("/#/agents/main");
  const menu = page.getByRole("navigation", { name: "Agent 的區塊" });
  await page.getByRole("button", { name: "改名" }).click();
  const dlg = page.getByRole("dialog", { name: "Agent main 改名" });
  await expect(dlg.getByRole("button", { name: "改名", exact: true })).toBeVisible();
  await expect(dlg.getByText("未儲存的變更")).toHaveCount(0);
  await dlg.getByRole("button", { name: "取消" }).click();
  await menu.getByRole("link", { name: "CLAUDE.md" }).click();
  await page.getByRole("textbox", { name: "CLAUDE.md" }).fill("# 還沒存");
  await menu.getByRole("link", { name: "基本資料" }).click();
  await page.getByRole("button", { name: "改名" }).click();
  await expect(dlg.getByText("這一頁有 1 項未儲存的變更，改名後會捨棄")).toBeVisible();
  await expect(dlg.getByRole("button", { name: "放棄變更並改名" })).toBeVisible();
});

test("新增 Agent：送出中關閉對話框後不換頁，只顯示通知；失敗也看得到", async ({ page, request }) => {
  await login(page);
  await page.goto("/#/agents");
  await request.get("/__e2e/delay?method=POST&path=/api/agents/save&ms=700");
  const dlg = page.getByRole("dialog", { name: "新增 Agent" });
  const add = async (name: string) => {
    await page.getByRole("button", { name: "新增 Agent" }).click();
    await dlg.getByLabel("名稱", { exact: true }).fill(name);
    await dlg.getByRole("button", { name: "新增" }).click();
    await dlg.getByRole("button", { name: "取消" }).click();
  };
  await add("late-one");
  await expect(page.locator("#toasts").getByText("已新增 late-one")).toBeVisible();
  await expect(page).toHaveURL(/#\/agents$/);
  await page.route("**/api/agents/save", async (r) => {
    await new Promise((ok) => setTimeout(ok, 500));
    await r.fulfill({ status: 409, json: { error: "too many agents" } });
  });
  await add("late-two");
  await expect(page.locator("#toasts").getByRole("alert")).toContainText("新增 Agent：數量超過上限");
});
