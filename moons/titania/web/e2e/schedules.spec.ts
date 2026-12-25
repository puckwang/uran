// 排程頁與對話內的稍後喚醒的 E2E (docs/web/schedules.md)。假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Page } from "@playwright/test";
import { settle, track } from "./settle";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

/** CSP 違規、頁面錯誤、style 屬性；測試刻意觸發的 400、409 以外不可有 console 錯誤 */
async function guard(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if (m.type() === "error" && !/status of 40[09]/.test(m.text())) errors.push(m.text());
  });
  await page.addInitScript(() => {
    document.addEventListener("securitypolicyviolation", (e) => {
      (window as unknown as { __v: string[] }).__v = [...((window as unknown as { __v?: string[] }).__v ?? []), e.effectiveDirective];
    });
  });
  return async () => {
    expect(await page.evaluate(() => (window as unknown as { __v?: string[] }).__v ?? [])).toEqual([]);
    expect(errors).toEqual([]);
    expect(await page.locator("main [style], dialog [style]").count()).toBe(0);
  };
}

async function choose(page: Page, name: string, option: string) {
  await page.getByRole("combobox", { name, exact: true }).click();
  await page.getByRole("option", { name: option, exact: true }).click();
}

test.beforeEach(async ({ page, request }) => {
  await request.get("/__e2e/reset");
  track(page);
});

test.use({ actionTimeout: 5000 });

test.afterAll(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("清單：等你啟用的在前、時間與結果；暫停、啟用、立即執行、刪除", async ({ page, request }) => {
  const done = await guard(page);
  await login(page);
  await page.getByRole("navigation", { name: "主要" }).getByRole("link", { name: "排程", exact: true }).click();
  await expect(page).toHaveURL(/#\/schedules$/);
  const rows = page.locator("table.sc-t tbody tr");
  await expect(rows).toHaveCount(5);
  await expect(rows.nth(0)).toContainText("每兩小時看 CI");
  await expect(rows.nth(0)).toContainText("Agent 建立");
  await expect(rows.nth(0)).toContainText("等你啟用");
  // 盯 MR：對象與所在的對話；不能立即執行
  await expect(rows.nth(1)).toContainText("等 alice 審查的 MR 有變動時");
  await expect(rows.nth(1).getByRole("button", { name: "立即執行 審查有變動的 MR" })).toHaveCount(0);
  await expect(rows.nth(2)).toContainText("每小時的 15 分");
  await expect(rows.nth(2)).toContainText("晚了 125 分鐘");
  await expect(rows.nth(3)).toContainText("週一到週五 09:00");
  await expect(rows.nth(3).getByRole("link", { name: "完成" })).toHaveAttribute("href", /#\/chats\//);
  // Agent 或使用者寫的名稱只當文字
  await expect(rows.nth(4)).toContainText("檢查相依套件 <img src=x>");
  await expect(rows.nth(4)).toContainText("回合失敗：打開對話看原因");
  await expect(rows.nth(4).getByRole("link", { name: "失敗" })).toHaveAttribute("href", /#\/chats\//);
  // 還沒啟用的不能立即執行
  await expect(page.getByRole("button", { name: "立即執行 每兩小時看 CI" })).toHaveCount(0);

  // Agent 提出的：先看到內容再啟用
  await page.getByRole("button", { name: "啟用 每兩小時看 CI" }).click();
  const enable = page.getByRole("dialog", { name: "啟用排程" });
  await expect(enable).toContainText("看 master 的 pipeline，失敗就回報");
  // 多行內容照原樣分行
  expect((await enable.getByLabel("內容", { exact: true }).innerText()).split("\n")).toHaveLength(3);
  await expect(enable).toContainText("接續上一次的對話");
  await enable.getByRole("button", { name: "確認啟用" }).click();
  await expect(page.getByRole("button", { name: "暫停 每兩小時看 CI" })).toBeVisible();
  await page.getByRole("button", { name: "暫停 整理前一天的 MR" }).click();
  await expect(page.getByRole("button", { name: "啟用 整理前一天的 MR" })).toBeVisible();
  await page.getByRole("button", { name: "立即執行 清理過期分支" }).click();
  await expect(page.getByText("幾秒內開始 清理過期分支")).toBeVisible();

  await page.getByRole("button", { name: "刪除 清理過期分支" }).click();
  const confirm = page.getByRole("dialog", { name: "刪除排程" });
  await confirm.getByRole("button", { name: "取消" }).click();
  await expect(rows).toHaveCount(5);
  await page.getByRole("button", { name: "刪除 清理過期分支" }).click();
  await confirm.getByRole("button", { name: "確認刪除" }).click();
  await expect(rows).toHaveCount(4);
  expect(await (await request.get("/__e2e/schedule-calls")).json()).toEqual([
    { id: 3, action: "resume" },
    { id: 1, action: "pause" },
    { id: 4, action: "run" },
    { id: 4, action: "remove" },
  ]);
  await done();
});

test("新增與修改：檢查欄位、頻率換成 cron、伺服器的錯誤顯示在欄位、未儲存先問", async ({ page, request }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/schedules");
  await page.getByRole("button", { name: "新增排程" }).click();
  const dialog = page.getByRole("dialog", { name: "新增排程" });
  await dialog.getByRole("button", { name: "新增", exact: true }).click();
  await expect(dialog.getByRole("textbox", { name: "名稱" })).toHaveAttribute("aria-invalid", "true");
  await expect(dialog.getByRole("textbox", { name: "內容" })).toHaveAttribute("aria-invalid", "true");
  expect(await (await request.get("/__e2e/schedule-calls")).json()).toEqual([]);

  await dialog.getByRole("textbox", { name: "名稱" }).fill("週報");
  await dialog.getByRole("textbox", { name: "內容" }).fill("整理這週的變更");
  await choose(page, "Agent", "reviewer");
  await choose(page, "頻率", "自訂 (cron)");
  await dialog.getByRole("textbox", { name: "cron" }).fill("0 9 30 2 *");
  await dialog.getByRole("button", { name: "新增", exact: true }).click();
  await expect(dialog.getByText("這個 cron 永遠不會執行 (例如 2 月 30 日)")).toBeVisible();
  await choose(page, "頻率", "每週");
  await choose(page, "星期", "星期五");
  await dialog.getByLabel("時間", { exact: true }).fill("17:30");
  await dialog.getByRole("radio", { name: "接續上一次的對話" }).check();
  await dialog.getByRole("checkbox", { name: "錯過時補跑一次" }).uncheck();
  await dialog.getByRole("button", { name: "新增", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByText("已新增 週報")).toBeVisible();
  await expect(page.locator("table.sc-t")).toContainText("每週五 17:30");
  const body = { agent: "reviewer", title: "週報", text: "整理這週的變更", cron: "30 17 * * 5", same_chat: true, catch_up: false };
  expect((await (await request.get("/__e2e/schedule-calls")).json()).at(-1)).toEqual(body);

  // 修改：填回原本的值；改了沒存要先問
  await page.getByRole("button", { name: "週報", exact: true }).click();
  const edit = page.getByRole("dialog", { name: "修改排程" });
  await expect(edit.getByLabel("時間", { exact: true })).toHaveValue("17:30");
  await expect(edit.getByRole("radio", { name: "接續上一次的對話" })).toBeChecked();
  await edit.getByLabel("時間", { exact: true }).fill("08:05");
  await page.keyboard.press("Escape");
  const ask = page.getByRole("dialog").last();
  await ask.getByRole("button", { name: /繼續|返回|取消/ }).first().click();
  await edit.getByRole("button", { name: "儲存" }).click();
  await expect(page.locator("table.sc-t")).toContainText("每週五 08:05");
  const calls = await (await request.get("/__e2e/schedule-calls")).json();
  expect(calls.at(-1)).toEqual({ ...body, id: expect.any(Number), cron: "5 8 * * 5" });
  await settle(page);
  await done();
});

test("對話：排程與喚醒開始的回合有標示；等待中的喚醒可立即喚醒、取消", async ({ page, request }) => {
  const done = await guard(page);
  await request.get("/__e2e/coordinator");
  const { id } = await (await request.get("/__e2e/wakes")).json();
  await login(page);
  await page.goto(`/#/chats/${id}`);
  await expect(page.getByText("排程：整理前一天的 MR")).toBeVisible();
  await expect(page.getByText("Agent 設定的喚醒：看 pipeline 結果")).toBeVisible();
  // 標題列只有下一次的時間與其他幾個，點開看內容
  const chip = page.getByRole("button", { name: /Agent 設定的喚醒$/ });
  await expect(chip).toHaveText(/^\d\d.*喚醒 \+1$/);
  await chip.click();
  const menu = page.getByRole("menu", { name: /Agent 設定的喚醒$/ });
  await expect(menu).toContainText("看 pipeline 結果 <b>");
  for (const width of [1280, 900, 390, 320]) {
    await page.setViewportSize({ width, height: 720 });
    await expect(menu, `${width}`).toBeInViewport({ ratio: 1 });
  }
  await page.setViewportSize({ width: 1280, height: 720 });
  await menu.getByRole("menuitem", { name: "取消喚醒：提醒 review" }).click();
  await expect(chip).toHaveText(/喚醒$/);
  await chip.click();
  await menu.getByRole("menuitem", { name: /^立即喚醒：看 pipeline/ }).click();
  await expect(chip).toHaveCount(0);
  expect(await (await request.get("/__e2e/schedule-calls")).json()).toEqual([
    { id: 22, action: "remove" },
    { id: 21, action: "run" },
  ]);
  // 排程頁不列喚醒
  await page.goto("/#/schedules");
  await expect(page.locator("table.sc-t tbody tr")).toHaveCount(5);
  await done();
});

test("開始不了的那一次沒有對話可連", async ({ page }) => {
  // 即時更新會推送假伺服器的清單，蓋掉下面的回覆
  await page.route("**/api/stream**", (r) => r.abort());
  await login(page);
  await page.route("**/api/schedules", async (r) => {
    const at = Date.now() - 3_600_000;
    await r.fulfill({ json: [{ id: 2, kind: "recurring", agent: "reviewer", chat: null, title: "檢查相依套件", text: "跑 cargo deny", cron: "30 18 * * 5", state: "active", same_chat: false, catch_up: true, by_agent: false, created_ms: at, next_ms: null, last_ms: at, last_result: "failed", note: "no engine", last_chat: null, last_chat_state: null }] });
  });
  await page.goto("/#/schedules");
  const row = page.locator("table.sc-t tbody tr").filter({ hasText: "檢查相依套件" }).locator(".sc-last");
  await expect(row).toContainText("no engine");
  await expect(row).toContainText("失敗");
  await expect(row.getByRole("link")).toHaveCount(0);
});

for (const width of [390, 1280]) {
  test(`排程頁在 ${width} px 沒有整頁的水平捲動`, async ({ page }) => {
    await page.setViewportSize({ width, height: 800 });
    await login(page);
    await page.goto("/#/schedules");
    await expect(page.locator("table.sc-t tbody tr")).toHaveCount(5);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);
    await page.getByRole("button", { name: "新增排程" }).click();
    const box = (await page.getByRole("dialog", { name: "新增排程" }).boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(width);
  });
}
