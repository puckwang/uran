// 工作模式 (docs/web/modes.md) 的 E2E：設定 → 工作模式的表、Agent 頁的模式區塊、任務面板的重新開啟、
// 任務頁不列 repo 任務、主對話的 Thread 卡片 (任務編號、model、effort)。假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

/** CSP 違規、頁面錯誤、alert；測試刻意觸發的 409 以外不可有 console 錯誤 */
async function guard(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if ((m.type() === "error" || m.type() === "warning") && !/status of 409/.test(m.text())) errors.push(m.text());
  });
  page.on("dialog", async (d) => {
    errors.push(`dialog: ${d.message()}`);
    await d.dismiss();
  });
  await page.addInitScript(() => {
    document.addEventListener("securitypolicyviolation", (e) => {
      (window as unknown as { __v: string[] }).__v = [...((window as unknown as { __v?: string[] }).__v ?? []), e.effectiveDirective];
    });
  });
  return async () => {
    expect(await page.evaluate(() => (window as unknown as { __v?: string[] }).__v ?? [])).toEqual([]);
    expect(errors).toEqual([]);
    expect(await page.locator("main [style], aside [style], dialog [style]").count()).toBe(0);
  };
}

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("設定 → 工作模式：勾選直接儲存該 Agent；放寬先確認 (取消不送出)，收窄不必確認；Agent 頁的連結帶區塊", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  // 開頁時讀到的 auto-1 (之後模擬開頁後別處改了模型)
  const auto1 = page.waitForResponse(/\/api\/agents\/detail\?name=auto-1$/);
  await page.goto("/#/settings/modes");
  const table = page.getByRole("region", { name: "Agent 的工作模式" });
  await expect(table.locator("tbody tr")).toHaveCount(3);
  // 對話一律開著，不能改
  for (const name of ["main", "auto-1", "reviewer"]) {
    await expect(table.getByRole("checkbox", { name: `${name} 的對話 (一律開著)` })).toBeChecked();
    await expect(table.getByRole("checkbox", { name: `${name} 的對話 (一律開著)` })).toBeDisabled();
  }
  // 初始值：main 開指揮 (只有自己)、auto-1 開任務佇列 (同時 2)、reviewer 只有對話
  await expect(table.getByRole("checkbox", { name: "main 的指揮" })).toBeChecked();
  await expect(table.getByRole("checkbox", { name: "main 的任務佇列" })).not.toBeChecked();
  await expect(table.getByRole("checkbox", { name: "auto-1 的任務佇列" })).toBeChecked();
  await expect(table.locator("tr", { hasText: "auto-1" }).locator(".wm-cell").nth(1)).toHaveText("同時 2 個");
  await expect(table.getByRole("checkbox", { name: "reviewer 的指揮" })).not.toBeChecked();

  // 放寬 (reviewer 開指揮)：先確認；取消時不送出、勾選回到原狀
  const saves: unknown[] = [];
  page.on("request", (r) => {
    if (r.url().endsWith("/api/agents/save")) saves.push(r.postDataJSON());
  });
  await table.getByRole("checkbox", { name: "reviewer 的指揮" }).click();
  const confirm = page.getByRole("dialog", { name: "放寬工作模式" });
  await expect(confirm).toContainText("放寬 reviewer 的工作模式：開啟指揮");
  await confirm.getByRole("button", { name: "取消" }).click();
  await expect(confirm).toHaveCount(0);
  await expect(table.getByRole("checkbox", { name: "reviewer 的指揮" })).not.toBeChecked();
  expect(saves).toEqual([]);
  // 確認後儲存：只改 reviewer 的模式，其他欄位維持原值
  await table.getByRole("checkbox", { name: "reviewer 的指揮" }).click();
  const save = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await page.getByRole("dialog", { name: "放寬工作模式" }).getByRole("button", { name: "儲存" }).click();
  const body = (await save).postDataJSON();
  expect(body).toMatchObject({ name: "reviewer", environment: "web", modes: ["coordinate"] });
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已儲存 reviewer 的工作模式" })).toBeVisible();
  await expect(table.getByRole("checkbox", { name: "reviewer 的指揮" })).toBeChecked();

  // 收窄 (auto-1 關任務佇列)：不確認，直接儲存。存檔前重讀詳細資料：開頁後別處改的模型不會被蓋回去
  const original = (await (await auto1).json()) as Record<string, unknown>;
  await page.route(/\/api\/agents\/detail\?name=auto-1$/, (route) => route.fulfill({ json: { ...original, model: "opus" } }));
  const save2 = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await table.getByRole("checkbox", { name: "auto-1 的任務佇列" }).click();
  expect((await save2).postDataJSON()).toMatchObject({ name: "auto-1", modes: [], model: "opus" });
  await page.unroute(/\/api\/agents\/detail\?name=auto-1$/);
  await expect(page.getByRole("dialog", { name: "放寬工作模式" })).toHaveCount(0);
  await expect(table.getByRole("checkbox", { name: "auto-1 的任務佇列" })).not.toBeChecked();

  // Agent 頁的連結帶「模式」區塊；那裡看到剛存的開關
  await table.getByRole("link", { name: "reviewer 的 Agent 頁" }).click();
  await expect(page).toHaveURL(/#\/agents\/reviewer\?section=modes$/);
  const co = page.getByRole("region", { name: "模式" }).getByRole("region", { name: "指揮" });
  await expect(co.getByRole("switch", { name: "指揮" })).toHaveAttribute("aria-checked", "true");
  // 切換區塊：網址跟著改；上一頁回到模式
  const nav = page.getByRole("navigation", { name: "Agent 的區塊" });
  await nav.getByRole("link", { name: "執行" }).click();
  await expect(page).toHaveURL(/#\/agents\/reviewer\?section=run$/);
  await expect(page.getByRole("region", { name: "模式" })).toHaveCount(0);
  await page.goBack();
  await expect(page).toHaveURL(/#\/agents\/reviewer\?section=modes$/);
  await expect(page.getByRole("region", { name: "模式" })).toBeVisible();
  // 不認得的區塊：不猜，回到總覽
  await page.goto("/#/agents/reviewer?section=nope");
  await expect(page.getByRole("navigation", { name: "Agent 的區塊" })).toHaveCount(0);
  await done();
});

test("任務面板：Thread 的任務重新開啟 (取消封存 Thread、回到處理中)；其他 done 的任務回到佇列；任務頁不列 repo 任務", async ({ page, request }) => {
  await request.get("/__e2e/coordinator");
  await request.get("/__e2e/thread-tasks");
  const done = await guard(page);
  await login(page);
  await page.goto("/#/tasks?status=all");
  const table = page.locator("main table.grid");
  await expect(table.locator("tbody tr", { hasText: "調查 CI 變慢的原因" })).toHaveCount(1);
  await expect(table.locator("tbody tr", { hasText: "clone team/app" })).toHaveCount(0);

  // Thread 的任務 (#40，Thread 已封存)：下一步只有重新開啟，說明寫明取消封存 Thread
  await page.goto("/#/tasks?id=40");
  const blade = page.getByRole("complementary", { name: "詳細" });
  const steps = blade.getByRole("group", { name: "下一步" });
  await expect(steps.getByRole("button")).toHaveText(["重新開啟"]);
  await expect(steps.getByRole("button", { name: "重新排入" })).toHaveCount(0);
  const reopen = page.waitForRequest((r) => r.url().endsWith("/api/tasks/40/reopen") && r.method() === "POST");
  await steps.getByRole("button", { name: "重新開啟" }).click();
  await reopen;
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已重新開啟任務 #40" })).toBeVisible();
  await expect(blade).toContainText("閒置");
  await expect(blade.getByRole("group", { name: "下一步" })).toHaveCount(0);
  // Thread 取消封存，回到閒置
  await page.goto("/#/chats/00000000-0000-4000-8000-000000000007");
  await expect(page.locator(".ch-head .ch-tags")).toContainText("閒置");

  // claim 中的 Thread 的任務 (#41)：跟著 Thread，沒有轉移
  await page.goto("/#/tasks?id=41");
  const blade41 = page.getByRole("complementary", { name: "詳細" });
  await expect(blade41).toContainText("待審查");
  await expect(blade41.getByRole("combobox", { name: "轉移給", exact: true })).toHaveCount(0);

  // 一般的 done 任務 (#9)：重新開啟回到佇列
  await page.goto("/#/tasks?id=9");
  const steps9 = page.getByRole("complementary", { name: "詳細" }).getByRole("group", { name: "下一步" });
  await expect(steps9.getByRole("button")).toHaveText(["重新開啟"]);
  await steps9.getByRole("button", { name: "重新開啟" }).click();
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已重新開啟任務 #9" })).toBeVisible();
  await expect(page.getByRole("complementary", { name: "詳細" })).toContainText("佇列中");
  await done();
});

test("任務面板：主對話已封存時重新開啟 Thread 的任務失敗並顯示原因，任務不變", async ({ page, request }) => {
  await request.get("/__e2e/coordinator");
  await request.get("/__e2e/thread-tasks");
  // 主對話已封存
  await request.get("/__e2e/thread-tasks?close_lead=1");
  await login(page);
  await page.goto("/#/tasks?id=40");
  const blade = page.getByRole("complementary", { name: "詳細" });
  await blade.getByRole("group", { name: "下一步" }).getByRole("button", { name: "重新開啟" }).click();
  await expect(page.getByRole("alert").filter({ hasText: "coordinator is archived" })).toBeVisible();
  await expect(blade).toContainText("· 完成");
  await page.goto("/#/chats/00000000-0000-4000-8000-000000000007");
  await expect(page.locator(".ch-head .ch-tags")).toContainText("已封存");
});

test("主對話的 Thread 卡片：任務編號、Agent、model、effort；沒有的省略", async ({ page, request }) => {
  await request.get("/__e2e/coordinator");
  await request.get("/__e2e/thread-tasks");
  const done = await guard(page);
  await login(page);
  await page.goto("/#/chats/00000000-0000-4000-8000-000000000001");
  const mr = page.getByRole("group", { name: "Thread：審 MR !42，重點看權限檢查" }).first();
  await expect(mr.locator(".co-tc-m")).toHaveText("任務 #41 · reviewer · opus · high");
  await expect(mr.locator(".co-tc-m")).toHaveAttribute("title", "任務 #41 · reviewer · opus · high");
  // 沒有任務、model、effort 的 Thread：只有 Agent
  const csv = page.getByRole("group", { name: "Thread：在報表頁加上匯出 CSV" }).first();
  await expect(csv.locator(".co-tc-m")).toHaveText("main");
  // 開在右分割：標頭的任務連到任務頁
  await mr.locator(".co-tc-a").click();
  const side = page.getByRole("region", { name: "Thread" });
  await expect(side.getByText("任務 #41")).toBeVisible();
  await done();
});

test("Thread 的任務在總覽的處理序列與頂列的處理中 (沒有任務回合)，可開 Thread；已結束的不列", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  const states = page.getByRole("banner").getByRole("list", { name: "狀態" });
  const board = page.getByRole("region", { name: "處理序列" });
  await expect(states.getByRole("link", { name: "處理中 1", exact: true })).toBeVisible();
  await page.request.get("/__e2e/coordinator");
  await page.request.get("/__e2e/thread-tasks");
  await page.reload();
  await expect(states.getByRole("link", { name: "處理中 1", exact: true })).toBeVisible();
  const card = board.getByRole("article", { name: "reviewer 任務 #41" });
  await expect(card).toContainText("GitLab MR team/web!42: 權限檢查");
  await expect(card.locator("header .bd-tk-t")).toHaveText("待審查");
  await expect(card.getByRole("link", { name: /^#41/ })).toHaveAttribute("href", "#/?task=41");
  // 已結束的 Thread 任務不在處理序列
  await expect(board.getByRole("article", { name: /任務 #40/ })).toHaveCount(0);
  await card.getByRole("link", { name: "看對話" }).click();
  await expect(page).toHaveURL(/#\/chats/);
  await expect(page.locator("#main")).toContainText("審 MR !42");
  await done();
});

test("Agent 沒標完成：任務頁顯示實際的狀態、不算處理中；步驟停止轉圈並標「未標完成」", async ({ page }) => {
  await page.request.get("/__e2e/coordinator");
  await page.request.get("/__e2e/thread-tasks");
  await page.request.get("/__e2e/plan-left");
  const done = await guard(page);
  await login(page);
  await page.goto("/#/tasks");
  const row = page.locator("main table.grid tbody tr", { hasText: "team/web!42" });
  await expect(row.locator(".tk-st")).toContainText("待審查");
  const flow = page.getByRole("list", { name: "流程" });
  await expect(flow.getByRole("link", { name: "另有 1 個停下" })).toBeVisible();
  await flow.getByRole("link", { name: /處理中/ }).click();
  await expect(page).toHaveURL(/status=running/);
  await expect(row).toHaveCount(0);
  await page.goto("/#/chats/00000000-0000-4000-8000-000000000003");
  const plan = page.getByRole("region", { name: "計畫" });
  await expect(plan.locator(".plan-cur")).toContainText("未標完成：修正並補測試");
  await plan.getByRole("button", { name: /計畫/ }).click();
  await expect(plan.locator(".plan-s.in_progress")).toHaveCount(0);
  await expect(plan.locator(".plan-s.unmarked .plan-i")).toHaveCSS("animation-name", "none");
  await expect(plan.locator(".plan-s.unmarked .plan-u")).toBeVisible();
  await done();
});

test("Agent：遠端控制 (打開時直接顯示後果、儲存只送這個欄位的變更、狀態與要做的事、最近的對話)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/agents/main?section=modes");
  const card = page.getByRole("region", { name: "遠端控制" });
  const toggle = card.getByRole("switch", { name: "遠端控制" });
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  // 關著時沒有設定列
  await expect(card).not.toContainText("Anthropic");
  await toggle.click();
  await expect(card).toContainText("對話與 tool 結果會存到 Anthropic 的伺服器");
  await expect(card).not.toContainText("狀態");
  const save = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await page.getByRole("button", { name: "儲存 Agent 設定" }).click();
  const body = (await save).postDataJSON();
  expect(body).toMatchObject({ name: "main", remote: true });
  for (const k of ["modes", "approves", "conduct"]) expect(body).not.toHaveProperty(k);
  await expect(card.getByRole("status")).toHaveText("啟動中");

  const show = async (state: string) => {
    await page.request.get(`/__e2e/remote?state=${state}`);
    await page.reload();
  };
  await show("login");
  await expect(card).toContainText("要先登入 Claude");
  await expect(card.locator("code")).toHaveText("uran agent main");
  await expect(card.getByRole("button", { name: "複製指令" })).toBeVisible();
  await expect(card.getByRole("link")).toHaveCount(0);
  await show("retry");
  await expect(card).toContainText("Error: could not reach claude.ai");
  await show("on");
  await expect(card.getByRole("status")).toHaveText("可以連線");
  const open = card.getByRole("link", { name: "在 Claude 開啟" });
  await expect(open).toHaveAttribute("href", "https://claude.ai/code?environment=env_e2e");
  await expect(open).toHaveAttribute("rel", "noopener noreferrer");
  await expect(card.getByRole("listitem")).toHaveCount(3);
  await expect(card.locator("img")).toHaveCount(0);
  // 窄螢幕：不超出畫面
  await page.setViewportSize({ width: 390, height: 800 });
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);

  // 關閉
  await toggle.click();
  await expect(card).not.toContainText("可以連線");
  const off = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await page.getByRole("button", { name: "儲存 Agent 設定" }).click();
  expect((await off).postDataJSON()).toMatchObject({ remote: false });
  await page.request.get("/__e2e/reset");
  await done();
});
