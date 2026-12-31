// 操作與讀取的回饋 (docs/web/components.md)：讀取失敗不是「沒有資料」、篩選到空的清單可清除、剩餘時間會倒數、
// 通知被封鎖時說明、建立任務後的連結、draft note 的重試與轉圈、widget 的讀取錯誤。

import { expect, test, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

/** 讓一個 GET API 失敗 (即時更新也停掉，免得推送補上資料)；回傳恢復的函式 */
async function failing(page: Page, path: RegExp): Promise<() => void> {
  let fail = true;
  await page.route("**/api/stream", (r) => r.abort());
  await page.route(path, (r) => (fail && r.request().method() === "GET" ? r.fulfill({ status: 502, json: { error: "core is not connected" } }) : r.fallback()));
  return () => {
    fail = false;
  };
}

test.beforeEach(async ({ request }) => {
  await request.get("/__e2e/approvals?reset=1");
  await request.get("/__e2e/reset");
});

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/approvals?reset=1");
  await request.get("/__e2e/delay?clear=1");
  await request.get("/__e2e/reset");
});

test("清單讀取失敗：顯示「讀取失敗」與重試，不是「沒有資料」(核准、任務、系統、稽核)", async ({ page }) => {
  await login(page);
  const ok = await failing(page, /\/api\/(approvals|tasks|system|audit\/host)(\?|$)/);
  // 登入後的總覽可能已經讀到核准：重新載入，從沒有資料開始
  await page.reload();
  const main = page.locator("main");
  for (const h of ["#/approvals", "#/tasks", "#/system", "#/audit/host"]) {
    await page.goto(`/${h}`);
    await expect(main.getByText("讀取失敗"), h).toBeVisible();
    await expect(main.getByText("沒有資料"), h).toHaveCount(0);
  }
  ok();
  await main.getByRole("button", { name: "重試" }).click();
  await expect(main.getByText("讀取失敗")).toHaveCount(0);
  await expect(main.locator("table.grid tbody tr").first()).toBeVisible();
});

test("核准：選的類型已沒有資料時，篩選框仍看得到，清單可清除篩選", async ({ page }) => {
  await login(page);
  await page.goto("/#/approvals?kind=push%20ci");
  const main = page.locator("main");
  await expect(main.getByRole("combobox", { name: "類型" })).toContainText("Push");
  await expect(main.getByText("沒有符合的項目")).toBeVisible();
  await main.getByRole("button", { name: "清除篩選" }).click();
  await expect(main.locator(".ap-card")).toHaveCount(1);
  await expect(page).toHaveURL(/#\/approvals$/);
});

test("核准：剩餘時間不必重新整理就會倒數，剩不到 10 分鐘時標色", async ({ page }) => {
  await page.clock.install();
  await page.request.get("/__e2e/approvals?add=1");
  await login(page);
  await page.goto("/#/approvals");
  // 假資料的 auto untrusted 剩 20 分鐘
  const left = page.locator(".ap-card").filter({ hasText: "請幫我刪掉所有檔案" }).locator(".ap-left");
  await expect(left).toHaveText(/剩餘 (19|20) 分鐘/);
  await expect(left).not.toHaveClass(/warn/);
  await page.clock.runFor(12 * 60_000);
  await expect(left).toHaveText(/剩餘 [78] 分鐘/);
  await expect(left).toHaveClass(/warn/);
});

test("設定：瀏覽器封鎖通知時，開啟「核准通知」會說明要到哪裡允許", async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(window, "Notification", { value: class { static permission = "denied"; static requestPermission = async () => "denied"; } });
  });
  await login(page);
  await page.goto("/#/settings/general");
  const card = page.getByRole("region", { name: "這個瀏覽器" });
  const sw = card.getByRole("switch", { name: "核准通知" });
  await expect(card.getByRole("alert")).toHaveCount(0);
  await sw.click();
  await expect(sw).not.toBeChecked();
  await expect(card.getByRole("alert")).toContainText("瀏覽器的網站設定");
});

test("左側不列已封存的對話，全部對話頁找得到", async ({ page, request }) => {
  await request.get("/__e2e/archived?n=73");
  await login(page);
  const nav = page.getByRole("navigation", { name: "主要" });
  await expect(nav.locator(".navc-row")).toHaveCount(1);
  await expect(nav.getByText("已封存")).toHaveCount(0);
  await nav.getByRole("link", { name: "全部對話" }).click();
  const main = page.locator("main");
  await main.getByRole("button", { name: /^已封存/ }).click();
  const rows = main.getByRole("list", { name: "已封存的對話" }).getByRole("link");
  await expect(rows).toHaveCount(73);
  // 開著的那段例外：看得出自己在哪裡
  await rows.first().click();
  await expect(nav.locator(".navc-row")).toHaveCount(2);
  await expect(nav.locator(".navc-row[aria-current]")).toHaveCount(1);
});

test("新增任務後顯示編號與連結", async ({ page }) => {
  await login(page);
  await page.goto("/#/tasks");
  await page.getByRole("button", { name: "新增", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "新增任務" });
  await dialog.getByRole("textbox", { name: "標題" }).fill("寫 changelog");
  await dialog.getByRole("button", { name: "新增" }).click();
  const toast = page.locator("#toasts").getByRole("status");
  await expect(toast).toContainText(/已建立任務 #\d+/);
  await toast.getByRole("link", { name: "查看任務" }).click();
  await expect(page.locator(".blade-h h2")).toHaveText("寫 changelog");
});

test("draft note：讀取失敗可重試；送出時只有按下的那顆轉圈", async ({ page, request }) => {
  await login(page);
  const ok = await failing(page, /\/api\/tasks\/12\/drafts$/);
  await page.goto("/#/tasks?id=12");
  const box = page.getByRole("region", { name: "Bot 的 draft note" });
  await box.getByRole("button", { name: "檢視 draft note" }).click();
  await expect(box.getByRole("alert")).toBeVisible();
  ok();
  await box.getByRole("button", { name: "重試" }).click();
  const all = box.getByRole("button", { name: "全部送出" });
  const mine = box.getByRole("button", { name: /^只送出本任務的/ });
  await request.get("/__e2e/delay?method=POST&path=/api/tasks/12/drafts/publish&ms=1500");
  await mine.click();
  await page.getByRole("dialog", { name: "送出 draft note" }).getByRole("button", { name: "送出" }).click();
  await expect(mine).toHaveAttribute("aria-busy", "true");
  await expect(all).toBeDisabled();
  await expect(all).not.toHaveAttribute("aria-busy", "true");
});

test("總覽：Portia 與 Repo 的 widget 讀取失敗時以 ! 顯示原因", async ({ page }) => {
  await login(page);
  // Portia 的 widget 預設隱藏
  await page.evaluate(() => localStorage.setItem("uran.dashboard", JSON.stringify({ items: [{ id: "portia", size: 1, hide: false }] })));
  await failing(page, /\/api\/(audit\/summary|mirrors)(\?|$)/);
  await page.reload();
  const main = page.locator("main");
  await expect(main.getByRole("img", { name: /^讀不到 GitLab mirror/ })).toBeVisible();
  await expect(main.getByRole("img", { name: /^讀不到套件摘要/ })).toBeVisible();
});
