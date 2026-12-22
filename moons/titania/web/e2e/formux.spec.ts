// 清單、表單、回饋與無障礙的 E2E：任務的排序與網址篩選、失敗任務的下一步、核准的排序與稽核連結、
// 對話依 Agent 篩選、資料庫未啟用時停用轉送、白名單的萬用字元、篩選地標、總覽的上次更新。
// 假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Locator, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

async function choose(scope: Page | Locator, name: string, option: string) {
  await scope.getByRole("combobox", { name, exact: true }).click();
  await scope.getByRole("option", { name: option, exact: true }).click();
}

test.beforeEach(async ({ request }) => {
  await request.get("/__e2e/approvals?reset=1");
  await request.get("/__e2e/reset");
});

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/approvals?reset=1");
  await request.get("/__e2e/reset");
});

test("任務：欄位排序、篩選寫進網址 (重新整理、開面板後保留；不合格的網址回到預設)", async ({ page }) => {
  await login(page);
  await page.goto("/#/tasks");
  const ids = page.locator("tbody tr td.tk-id");
  await expect(ids.first()).toBeVisible();
  const th = page.getByRole("columnheader", { name: "ID" });
  await th.getByRole("button").click();
  await expect(th).toHaveAttribute("aria-sort", "ascending");
  const asc = (await ids.allTextContents()).map(Number);
  expect(asc).toEqual([...asc].sort((a, b) => a - b));
  await th.getByRole("button").click();
  await expect(th).toHaveAttribute("aria-sort", "descending");
  expect((await ids.allTextContents()).map(Number)).toEqual([...asc].reverse());
  // 狀態排序：處理中在前
  await page.getByRole("columnheader", { name: "狀態" }).getByRole("button").click();
  await expect(page.locator("tbody tr").first()).toContainText("處理中");

  // 篩選寫進網址
  await choose(page, "狀態", "全部");
  await expect(page).toHaveURL(/#\/tasks\?status=all$/);
  await page.getByRole("searchbox", { name: "依標題篩選" }).fill("失敗");
  await expect(page).toHaveURL(/#\/tasks\?status=all&q=%E5%A4%B1%E6%95%97$/);
  await expect(ids).toHaveText(["7"]);
  await page.reload();
  await expect(page.getByRole("searchbox", { name: "依標題篩選" })).toHaveValue("失敗");
  await expect(page.getByRole("combobox", { name: "狀態", exact: true })).toContainText("全部");
  await expect(ids).toHaveText(["7"]);
  // 開任務面板：篩選留在網址
  await page.getByRole("link", { name: "失敗的任務" }).click();
  await expect(page).toHaveURL(/#\/tasks\?id=7&status=all&q=%E5%A4%B1%E6%95%97$/);
  await expect(page.locator(".blade")).toBeVisible();
  await page.locator(".blade").getByRole("button", { name: "關閉" }).click();
  await expect(page).toHaveURL(/#\/tasks\?status=all&q=%E5%A4%B1%E6%95%97$/);
  await expect(page.getByRole("searchbox", { name: "依標題篩選" })).toHaveValue("失敗");
  // 重複的鍵：整個忽略
  await page.goto("/#/tasks?status=all&status=open");
  await expect(page.getByRole("combobox", { name: "狀態", exact: true })).toContainText("未結束");
  await expect(page.getByRole("searchbox", { name: "依標題篩選" })).toHaveValue("");
  // 導覽回到任務：預設篩選
  await page.goto("/#/tasks?q=roadmap");
  await expect(page.getByRole("searchbox", { name: "依標題篩選" })).toHaveValue("roadmap");
  await page.getByRole("navigation", { name: "主要" }).getByRole("link", { name: "任務" }).click();
  await expect(page.getByRole("searchbox", { name: "依標題篩選" })).toHaveValue("");
  // 無篩選的網址 → 在頁面上改篩選 → 開無篩選的連結 (例如鈴鐺)：回到預設篩選，畫面與網址一致
  await choose(page, "狀態", "全部");
  await page.getByRole("searchbox", { name: "依標題篩選" }).fill("失敗");
  await expect(page).toHaveURL(/#\/tasks\?status=all&q=%E5%A4%B1%E6%95%97$/);
  await page.evaluate(() => {
    window.location.hash = "#/tasks?id=7";
  });
  await expect(page.locator(".blade")).toBeVisible();
  await expect(page).toHaveURL(/#\/tasks\?id=7$/);
  await expect(page.getByRole("searchbox", { name: "依標題篩選" })).toHaveValue("");
  await expect(page.getByRole("combobox", { name: "狀態", exact: true })).toContainText("未結束");
});

test("失敗任務：依原因的下一步；交給其他 Agent 先重新排入再立即開始", async ({ page, request }) => {
  await request.get("/__e2e/queue?agents=main");
  await login(page);
  await page.goto("/#/tasks?id=7");
  const steps = page.getByRole("group", { name: "下一步" });
  await expect(steps.getByRole("button", { name: "重新排入" })).toBeVisible();
  await expect(steps.getByRole("button", { name: "交給其他 Agent" })).toBeVisible();
  await expect(steps.getByRole("link", { name: "看 log" })).toHaveAttribute("href", "#/audit/tasks?q=task%3D7%20");
  await steps.getByRole("button", { name: "交給其他 Agent" }).click();
  const dlg = page.getByRole("dialog", { name: "交給其他 Agent #7" });
  await dlg.getByRole("combobox", { name: "Agent" }).click();
  // 原本的 Agent (reviewer) 不在選項裡
  await expect(page.getByRole("option", { name: "reviewer", exact: true })).toHaveCount(0);
  await page.getByRole("option", { name: "main", exact: true }).click();
  await dlg.getByRole("button", { name: "重新排入並開始" }).click();
  await expect(page).toHaveURL(/#\/chats\/[0-9a-f-]{36}$/);
  await page.goto("/#/tasks?id=7");
  await expect(page.locator(".blade")).toContainText("處理中");
});

test("核准：排序下拉；核准後的訊息連到稽核", async ({ page }) => {
  await page.request.get("/__e2e/approvals?reset=1&add=1");
  await login(page);
  await page.goto("/#/approvals");
  await expect(page.getByRole("combobox", { name: "排序", exact: true })).toContainText("先到期");
  await choose(page, "排序", "Agent");
  const agents = await page.locator(".ap-card .ap-meta").allTextContents();
  // 依 Agent 排序 (同一任務的核准仍分在一組，所以只看第一張)
  const names = agents.map((t) => t.split(" ")[0]!);
  expect(names[0]).toBe([...names].sort()[0]);
  // 已處理可依狀態；回到待核准時沒有「狀態」排序，回到預設 (先到期)
  await choose(page, "狀態", "已處理");
  await expect(page.getByRole("combobox", { name: "排序", exact: true })).toContainText("Agent");
  await choose(page, "排序", "狀態");
  await choose(page, "狀態", "待核准");
  await expect(page.getByRole("combobox", { name: "排序", exact: true })).toContainText("先到期");
  // 核准低風險的一張：訊息含編號與稽核連結
  const card = page.locator(".ap-card.ap-low").first();
  await card.getByRole("button", { name: "核准" }).click();
  await page.getByRole("dialog", { name: "看全文後核准" }).getByRole("button", { name: "核准", exact: true }).click();
  const toast = page.getByRole("status").filter({ hasText: /已核准 #\d+/ });
  await expect(toast).toBeVisible();
  const link = toast.getByRole("link", { name: "在稽核查看" });
  await expect(link).toHaveAttribute("href", /^#\/audit\/tasks\?q=approval_approved%20\d+$/);
});

test("對話：依 Agent 篩選清單", async ({ page }) => {
  await login(page);
  for (const agent of ["main", "auto-1"]) {
    await page.goto("/#/chats/new");
    const pane = page.getByRole("region", { name: "新對話" });
    await choose(pane, "Agent", agent);
    const first = pane.getByRole("textbox", { name: "第一句" });
    await first.fill(`問 ${agent}`);
    await first.press("Enter");
    await expect(page).toHaveURL(/#\/chats\/[0-9a-f-]{36}$/);
  }
  // 全部對話頁
  await page.goto("/#/chats");
  const list = page.locator("main");
  await expect(list.locator(".ch-row")).toHaveCount(2);
  await choose(list, "Agent", "auto-1");
  await expect(list.locator(".ch-row")).toHaveCount(1);
  await expect(list.locator(".ch-row")).toContainText("auto-1");
  await choose(list, "Agent", "全部");
  await expect(list.locator(".ch-row")).toHaveCount(2);
});

test("設定：資料庫未啟用時轉送區停用 (! 說明)；白名單輸入 *. 時即時說明改用含子網域", async ({ page }) => {
  await login(page);
  await page.goto("/#/settings/db");
  const fwd = page.getByRole("region", { name: "轉送到主機" });
  await expect(fwd).toHaveAttribute("aria-disabled", "true");
  await expect(fwd.getByRole("button", { name: "暫時轉送" })).toBeDisabled();
  await expect(fwd.getByRole("button", { name: "永久轉送" })).toBeDisabled();
  await expect(fwd.getByRole("img", { name: /資料庫未啟用/ })).toBeVisible();
  await expect(fwd).not.toContainText("資料庫未啟用");

  await page.goto("/#/settings/network");
  await page.getByRole("button", { name: "新增" }).click();
  const dlg = page.getByRole("dialog", { name: "新增網域" });
  await dlg.getByRole("textbox", { name: "網域" }).fill("*.example.com");
  await expect(dlg.getByRole("alert")).toHaveText("不用 *：輸入 example.com 並勾選「含子網域」(也包含 example.com 本身)");
  await dlg.getByRole("textbox", { name: "網域" }).fill("example.com");
  await expect(dlg.getByRole("alert")).toHaveCount(0);
});

test("無障礙：篩選是 search 地標、總覽的列說明可按 Enter、widget 顯示上次更新", async ({ page }) => {
  await login(page);
  await page.goto("/#/tasks");
  await expect(page.getByRole("search", { name: "篩選" })).toBeVisible();
  await page.goto("/#/");
  const w = page.getByRole("region", { name: "Agent", exact: true });
  await expect(w.locator(".w-upd")).toHaveText("剛剛");
  await expect(w.locator(".w-upd")).toHaveAttribute("title", /^資料更新於 \d{2}:\d{2}:\d{2}，有變化時自動更新$/);
  const row = w.locator("tr.ov-row").first();
  await expect(row).toHaveAttribute("aria-describedby", "ov-row-hint");
  await expect(page.locator("#ov-row-hint")).toHaveText("按 Enter 在側邊欄看詳細");
  // 圖表的文字替代含時間範圍與合計
  await expect(page.locator("svg.ov-trend")).toHaveAttribute("aria-label", /^過去 1 小時 \d+ 個任務：完成 \d+、失敗 \d+、核准請求 \d+$/);
});

test("新對話：送出成功後馬上回到新增對話 (同一輪換頁)，輸入框仍可用", async ({ page }) => {
  // 比 App 早登記：處理換到新對話的 hashchange 時，網址已經又是新增對話 (元件沒有卸載)
  await page.addInitScript(() => {
    window.addEventListener("hashchange", (e) => {
      if (/#\/chats\/[0-9a-f-]{36}$/.test(e.newURL)) history.replaceState(null, "", "#/chats/new");
    });
  });
  await login(page);
  await page.goto("/#/chats/new");
  const first = page.getByRole("textbox", { name: "第一句" });
  await first.fill("你好");
  await first.press("Enter");
  await expect(first).toHaveValue("");
  await expect(page).toHaveURL(/#\/chats\/new$/);
  await expect(first).toBeEnabled();
});

test("開始對話期間離開或取消：不被拉回，以通知附對話連結", async ({ page, request }) => {
  await login(page);
  await request.get("/__e2e/delay?method=POST&path=/api/chats/start&ms=800");
  try {
    await page.goto("/#/chats/new");
    const first = page.getByRole("textbox", { name: "第一句" });
    await first.fill("你好");
    await first.press("Enter");
    await page.getByRole("navigation", { name: "主要" }).getByRole("link", { name: "任務", exact: true }).click();
    const link = page.getByRole("status").getByRole("link", { name: "開啟對話" });
    await expect(link).toBeVisible();
    await expect(page).toHaveURL(/#\/tasks$/);
    await link.click();
    await expect(page).toHaveURL(/#\/chats\/[0-9a-f-]{36}$/);
    // 任務的「立即開始」按了開始後取消對話框
    await page.goto("/#/tasks?id=16");
    await page.locator(".blade").getByRole("button", { name: "立即開始" }).click();
    const dialog = page.getByRole("dialog", { name: /^立即開始/ });
    await dialog.getByRole("checkbox", { name: "我看過來源與內容，仍要開始" }).check();
    await dialog.getByRole("button", { name: "開始", exact: true }).click();
    await dialog.getByRole("button", { name: "取消" }).click();
    await expect(page.getByRole("status").getByRole("link", { name: "開啟對話" })).toBeVisible();
    await expect(page).toHaveURL(/#\/tasks\?id=16$/);
  } finally {
    await request.get("/__e2e/delay?clear=1");
  }
});

test("立即開始：讀不到對話清單時顯示錯誤並可重試", async ({ page }) => {
  let fail = true;
  await login(page);
  await page.goto("/#/tasks?id=16");
  await page.route("**/api/chats?*", (r) => (fail ? r.fulfill({ status: 503, json: { error: "too many requests" } }) : r.continue()));
  await page.locator(".blade").getByRole("button", { name: "立即開始" }).click();
  const err = page.getByRole("dialog", { name: /^立即開始/ }).getByRole("alert");
  await expect(err).toBeVisible();
  fail = false;
  await err.getByRole("button", { name: "重試" }).click();
  await expect(err).toHaveCount(0);
});
