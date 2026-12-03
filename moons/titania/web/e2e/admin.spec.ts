// 系統、總覽、Agent 資源與 auto、稽核頁、任務詳情、設定說明、學習模式、session 的 E2E。
// 假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Page } from "@playwright/test";

const env = (globalThis as { process?: { env: Record<string, string | undefined> } }).process?.env ?? {};

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.getByRole("navigation", { name: "主要" })).toBeVisible();
}

/** CSP 違規 (style 屬性、inline script) 與頁面錯誤 */
async function guard(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if (m.type() === "error" && !/status of 40[019]/.test(m.text())) errors.push(m.text());
  });
  await page.addInitScript(() => {
    document.addEventListener("securitypolicyviolation", (e) => {
      (window as unknown as { __v: string[] }).__v = [...((window as unknown as { __v?: string[] }).__v ?? []), e.effectiveDirective];
    });
  });
  return async () => {
    expect(await page.evaluate(() => (window as unknown as { __v?: string[] }).__v ?? [])).toEqual([]);
    expect(errors).toEqual([]);
  };
}

test.afterAll(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("系統：每個容器的狀態 (中文)、CPU (占全部 CPU) 與 RAM 長條 (≥ 80% 黃、≥ 90% 紅)、Swap 只有 agent、log 面板 (隱藏次要欄)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.getByRole("navigation", { name: "主要" }).getByRole("link", { name: "系統" }).click();
  await expect(page.locator("main h1")).toHaveText("系統");
  const rows = page.locator("table.sys-grid tbody tr");
  await expect(rows).toHaveCount(8);
  const agent = rows.filter({ hasText: "agent" });
  // 4 核、單核 183.5% → 占全部 CPU 45.9% (數字與長條同一個基準)
  await expect(agent).toContainText("45.9%");
  await expect(agent).toContainText("執行中");
  await expect(page.locator("table.sys-grid")).not.toContainText("running");
  await expect(agent).toContainText("512.0 MiB / 2.0 GiB");
  // agent RAM 6.9 / 8 GiB = 86% → 黃；portia 7.3 / 7.6 = 96% → 紅；egress 低 → 一般
  await expect(agent.locator(".ch-bar").nth(1)).toHaveClass(/ch-warn/);
  await expect(rows.filter({ hasText: "portia" }).locator(".ch-bar").nth(1)).toHaveClass(/ch-bad/);
  await expect(rows.filter({ hasText: "egress" }).locator(".ch-bar").nth(1)).toHaveClass(/ch-ok/);
  // Swap 只有 agent (其他為 —)；截斷的 Port 有 title
  await expect(rows.filter({ hasText: "egress" }).locator("td").nth(4)).toHaveText("—");
  await expect(rows.filter({ hasText: "egress" }).locator("td").nth(7)).toHaveAttribute("title", "3128/tcp");
  // 長條以 SVG 屬性設定長度 (沒有 style 屬性)
  expect(await page.locator("main [style]").count()).toBe(0);
  await rows.filter({ hasText: "egress" }).getByRole("button", { name: "egress" }).click();
  const blade = page.getByRole("complementary", { name: "詳細" });
  await expect(blade).toContainText("Log · egress");
  await expect(blade.locator("pre")).toContainText("egress line 4 token=[secret]");
  // log 面板開啟時隱藏 Swap、網路、PIDs、Port，表格不超出
  await expect(page.locator("table.sys-grid th.sys-opt").first()).toBeHidden();
  const wrap = page.locator(".has-blade .tablewrap");
  expect(await wrap.evaluate((e) => e.scrollWidth <= e.clientWidth + 1)).toBe(true);
  const req = page.waitForRequest((r) => /\/api\/logs\?service=egress&lines=500$/.test(r.url()));
  await blade.getByRole("combobox", { name: "行數" }).click();
  await page.getByRole("option", { name: "500 行" }).click();
  await req;
  await page.getByRole("button", { name: "Auto log" }).click();
  await expect(blade).toContainText("Log · Auto");
  await done();
});

test("總覽：沒有「全部」連結、標題可點、待處理、三個圓餅、每服務與每個 agent 的長條；分頁標題有待核准數", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await expect(page).toHaveTitle("(1) uran");
  await expect(page.locator("main a.more")).toHaveCount(0);
  await expect(page.getByRole("link", { name: "全部" })).toHaveCount(0);
  const titles = page.locator(".wh h2 a");
  await expect(titles).toHaveText(["系統", "Agent", "任務", "待核准", "最近的主機稽核"]);
  await expect(page.locator(".ov-pending li")).toHaveText(["Agent image 已建置 9 天", "1 個設定變更待確認", "套件學習已結束，待勾選加入"]);
  const sys = page.locator(".w").filter({ has: page.getByRole("link", { name: "系統" }) });
  await expect(sys.locator("figure.ch-pie")).toHaveCount(3);
  await expect(sys.locator("figcaption .ch-pie-t")).toHaveText(["CPU", "RAM", "Swap"]);
  // Swap 512 MiB / 2 GiB = 25%
  await expect(sys.locator("figure.ch-pie").nth(2)).toContainText("25%");
  await expect(sys.locator(".ov-usage tbody tr")).toHaveCount(8);
  // 欄頭 CPU、RAM
  await expect(sys.locator(".ov-usage thead th").nth(1)).toHaveText("CPU");
  await expect(sys.locator(".ov-usage thead th").nth(2)).toHaveText("RAM");
  // 狀態取最嚴重的用量 (RAM 90%、portia 96%)，不是「正常」
  await expect(sys.locator(".wh .st")).toHaveText("用量過高");
  await expect(sys.locator(".wh .st")).toHaveClass(/st-bad/);
  const ag = page.locator(".w").filter({ has: page.getByRole("link", { name: "Agent" }) });
  await expect(ag.locator(".ov-usage thead th").nth(1)).toHaveText("CPU");
  // 4 核、單核 152% → 38.0%；RAM 2.4 GiB / agent 容器上限 8 GiB = 30%
  const mainRow = ag.locator("tbody tr").filter({ hasText: "main" });
  await expect(mainRow).toContainText("38.0%");
  expect(Number(await mainRow.locator(".ch-bar").nth(1).locator(".ch-fill").getAttribute("width"))).toBeCloseTo(30, 5);
  // 沒有資料的 agent 不畫空長條
  await expect(ag.locator("tbody tr").filter({ hasText: "reviewer" }).locator(".ch-bar")).toHaveCount(0);
  // 待核准：agent 名稱緊接在動作之後
  const ap = page.locator(".w").filter({ has: page.getByRole("link", { name: "待核准" }) });
  await expect(ap.locator("tbody tr").first().locator("td")).toHaveCount(1);
  await expect(ap.locator("tbody tr").first().locator(".tag")).toHaveText("main");
  await titles.filter({ hasText: "系統" }).click();
  await expect(page).toHaveURL(/#\/system$/);
  await done();
});

test("Agent：auto 狀態列 (進行中的任務、未就緒原因)、啟動 (警示、分鐘數、結束時間)、停止；auto 標籤與任務剩餘時間；點卡片看程序", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/agents");
  const bar = page.locator(".ag-auto");
  await expect(bar).toContainText("Auto 關閉");
  await expect(bar).toContainText("24 小時任務 3 / 20");
  // Auto 關閉但仍有任務在跑
  await expect(bar).toContainText("進行中的任務 1");
  await bar.getByRole("button", { name: "啟動" }).click();
  const dlg = page.getByRole("dialog", { name: "啟動 Auto" });
  await expect(dlg.locator(".lz-warn")).toContainText("最多 2 個無人值守的 agent");
  // 預填 auto.duration_minutes，顯示單位、範圍與結束時間
  await expect(dlg.getByLabel("分鐘")).toHaveValue("30");
  await expect(dlg).toContainText("分鐘 (1–1440)");
  await expect(dlg.locator(".lz-end")).toHaveText(/^將於 (\d{2}\/\d{2} )?\d{2}:\d{2} 結束$/);
  expect(await dlg.getByLabel("分鐘").evaluate((e) => e.getBoundingClientRect().width)).toBeLessThanOrEqual(130);
  await dlg.getByLabel("分鐘").fill("1441");
  await dlg.getByRole("button", { name: "確認啟動" }).click();
  await expect(dlg).toContainText("1 到 1440 分鐘");
  await dlg.getByLabel("分鐘").fill("45");
  const start = page.waitForRequest((r) => r.url().endsWith("/api/auto/start") && r.method() === "POST");
  await dlg.getByRole("button", { name: "確認啟動" }).click();
  expect((await start).postDataJSON()).toEqual({ minutes: 45 });
  await expect(bar).toContainText("Auto 開啟");
  await expect(bar).toContainText(/剩餘 (44|45) 分/);
  await bar.getByRole("button", { name: "停止" }).click();
  await expect(bar).toContainText("Auto 關閉");
  const auto1 = page.locator(".acard").filter({ hasText: "auto-1" });
  await expect(auto1.locator(".tag")).toHaveText("auto");
  // 任務剩餘時間：中性色 (> 2 分鐘)
  await expect(auto1.locator(".ag-usage")).toContainText("任務剩餘");
  await expect(auto1.locator(".ag-left")).toHaveText("7 分");
  await expect(auto1.locator(".ag-left")).not.toHaveClass(/warn/);
  const main = page.locator(".acard").filter({ hasText: "main" });
  await expect(main).toContainText("背景程序");
  await expect(page.locator(".acard").filter({ hasText: "reviewer" }).locator(".ch-bar")).toHaveCount(0);
  await expect(main.locator(".ag-bg")).toHaveText("2");
  await main.getByRole("button", { name: "main 的詳細" }).click();
  const blade = page.getByRole("complementary", { name: "詳細" });
  await expect(blade.locator("figure.ch-pie")).toHaveCount(2);
  // RAM 2.4 GiB / agent 容器上限 8 GiB = 30%
  await expect(blade.locator("figure.ch-pie").nth(1)).toContainText("30%");
  await expect(blade.locator("figure.ch-pie").nth(1)).toContainText("2.4 GiB / 8.0 GiB");
  await expect(blade.locator("table tbody tr")).toHaveCount(3);
  // 指令：鍵盤也能展開完整內容
  const cmd = blade.locator("tbody tr").first().getByRole("button");
  await expect(cmd).toHaveAttribute("aria-expanded", "false");
  await cmd.focus();
  await page.keyboard.press("Enter");
  await expect(cmd).toHaveAttribute("aria-expanded", "true");
  await expect(blade).toContainText("--token [secret]");
  // agent 程序的指令只以文字顯示
  await expect(blade.locator("tbody tr").nth(2)).toContainText("<img src=x onerror=alert(1)>");
  expect(await page.locator("main img").count()).toBe(0);

  // 未就緒：原因直接顯示在狀態列 (連到設定)，啟動停用
  await page.request.get("/__e2e/auto?ready=0");
  await page.getByRole("button", { name: "重新整理" }).click();
  await expect(bar.getByRole("link", { name: "需要啟用 GitLab" })).toHaveAttribute("href", "#/settings/gitlab");
  await expect(bar.getByRole("button", { name: "啟動" })).toBeDisabled();
  await page.request.get("/__e2e/auto?ready=1");
  await done();
});

test("稽核：內層選單、摘要、主機的篩選、Tool 的 agent 篩選、網站與套件一鍵允許 (確認後才送出)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/audit");
  const sub = page.getByRole("navigation", { name: "稽核" });
  await expect(sub.getByRole("link")).toHaveText(["摘要", "主機", "任務事件", "Tool", "拒絕的操作", "網站", "套件"]);
  await expect(page.locator(".au-card").first()).toContainText("412");
  await expect(page.locator("main")).not.toContainText("Prompt");

  await sub.getByRole("link", { name: "主機" }).click();
  const range = page.locator(".foot-range");
  await expect(range).toHaveText("1 - 50 / 250");
  const req = page.waitForRequest((r) => /\/api\/audit\/host\?days=7&q=&category=logins&origin=all&event=&page=1&size=50$/.test(r.url()));
  await page.getByRole("combobox", { name: "類別", exact: true }).click();
  await page.getByRole("option", { name: "登入", exact: true }).click();
  await req;
  await expect(page.locator("table.grid tbody tr").first()).toContainText("web_login");
  // 來源欄
  await expect(page.locator("table.grid thead th").nth(1)).toHaveText("來源");
  await expect(page.locator("table.grid tbody tr").first().locator("td").nth(1)).toHaveText("WebUI");
  // 事件是有搜尋 icon 的輸入框 (不是下拉)；格式錯誤不送出
  await expect(page.getByRole("combobox", { name: "事件" })).toHaveCount(0);
  await page.getByLabel("事件").fill("Web Login");
  await page.getByLabel("事件").press("Enter");
  await expect(page.locator(".msgbar")).toContainText("只能用 a-z 與 _");
  // 失焦時送出
  await page.getByLabel("事件").fill("web_logout");
  const byEvent = page.waitForRequest((r) => /\/api\/audit\/host\?.*&event=web_logout&/.test(r.url()));
  await page.getByLabel("事件").blur();
  await byEvent;
  await expect(page.locator("table.grid tbody tr")).toHaveCount(1);

  await sub.getByRole("link", { name: "Tool" }).click();
  await expect(range).toHaveText("1 - 45 / 45");
  await expect(page.locator("table.grid tbody tr").first()).toContainText("<img src=x onerror=alert(1)>");
  // Agent 篩選是下拉 (agent 清單)
  await page.getByRole("combobox", { name: "Agent", exact: true }).click();
  await expect(page.getByRole("listbox").getByRole("option")).toHaveText(["全部", "main", "auto-1", "reviewer"]);
  await page.getByRole("option", { name: "main" }).click();
  await expect(range).toHaveText("1 - 22 / 22");
  // 失敗有圖示 (不只靠顏色)
  await expect(page.locator("table.grid tbody tr").filter({ hasText: "失敗" }).first().locator(".bad-t svg")).toHaveCount(1);

  // 網站：封鎖的列可一鍵允許 (去掉 port)，取消時不送出
  await sub.getByRole("link", { name: "網站" }).click();
  await expect(page.getByRole("combobox", { name: "Agent", exact: true })).toHaveCount(0);
  // 允許欄有表頭 (螢幕閱讀器)
  await expect(page.locator("table.grid thead th").last()).toHaveText("操作");
  // port 造成的封鎖：沒有允許
  await expect(page.locator("table.grid tbody tr").filter({ hasText: "blocked3.example.com:22" }).getByRole("button")).toHaveCount(0);
  const blocked = page.locator("table.grid tbody tr").filter({ hasText: "blocked0.example.com:443" }).first();
  await blocked.getByRole("button", { name: "允許" }).click();
  const confirm = page.getByRole("dialog", { name: "確認允許" });
  await expect(confirm).toContainText("允許 agent 連線到 blocked0.example.com？");
  // 名稱來自 agent：提醒確認；一般網域沒有國際化網域的標示
  await expect(confirm).toContainText("名稱來自 agent 的請求，請確認確實需要。");
  await expect(confirm).not.toContainText("xn--");
  await confirm.getByRole("button", { name: "取消" }).click();
  await blocked.getByRole("button", { name: "允許" }).click();
  const post = page.waitForRequest((r) => r.url().endsWith("/api/settings/network") && r.method() === "POST");
  await confirm.getByRole("button", { name: "允許" }).click();
  expect((await post).postDataJSON()).toEqual({ domain: "blocked0.example.com", include_subdomains: false });
  await expect(page.locator(".au-done")).toHaveText("已加入白名單");
  // 同網域的列都改顯示「已允許」
  await expect(page.locator("table.grid tbody tr").filter({ hasText: "blocked0.example.com:443" }).locator("td.au-act")).toHaveText(["已允許", "已允許"]);
  // 放行的列沒有按鈕
  await expect(page.locator("table.grid tbody tr").filter({ hasText: "api.anthropic.com:443" }).first().getByRole("button")).toHaveCount(0);

  await sub.getByRole("link", { name: "套件" }).click();
  // 版本欄只有版本；原因為中文；白名單以外的拒絕原因沒有允許
  await expect(page.locator("table.grid tbody tr").first().locator("td").nth(3)).toHaveText("1.3.0");
  await expect(page.locator("table.grid tbody tr").first()).toContainText("拒絕：不在白名單");
  await expect(page.locator("table.grid tbody tr").filter({ hasText: "拒絕：無法辨識的請求" }).getByRole("button")).toHaveCount(0);
  const denied = page.locator("table.grid tbody tr").filter({ has: page.getByRole("cell", { name: "left-pad-4", exact: true }) });
  await denied.getByRole("button", { name: "允許" }).click();
  await expect(page.getByRole("dialog", { name: "確認允許" })).toContainText("允許 npm 套件 left-pad-4？名稱來自 agent 的請求，請確認確實需要。");
  const pk = page.waitForRequest((r) => r.url().endsWith("/api/settings/packages") && r.method() === "POST");
  await page.getByRole("dialog", { name: "確認允許" }).getByRole("button", { name: "允許" }).click();
  expect((await pk).postDataJSON()).toEqual({ ecosystem: "npm", name: "left-pad-4" });
  await expect(denied.locator("td.au-act")).toHaveText("已允許");
  const lists = await (await page.request.get("/__e2e/lists")).json();
  expect(lists.network.some((n: { domain: string }) => n.domain === "blocked0.example.com")).toBe(true);
  await done();
});

test("任務詳情：事件時間軸、GitLab 連結 (新分頁、noopener)、跳到稽核並帶入篩選", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/tasks");
  await page.getByRole("button", { name: "MR !34 review: 修正登入流程" }).click();
  const blade = page.getByRole("complementary", { name: "詳細" });
  await expect(blade.locator(".tk-tl li")).toHaveCount(2);
  await expect(blade.locator(".tk-tl li").nth(1)).toContainText("claimed");
  const gl = blade.getByRole("link", { name: "GitLab" });
  await expect(gl).toHaveAttribute("href", "https://gitlab.example.com/group/app/-/merge_requests/34");
  await expect(gl).toHaveAttribute("target", "_blank");
  await expect(gl).toHaveAttribute("rel", "noopener noreferrer");
  await blade.getByRole("link", { name: "稽核" }).click();
  await expect(page).toHaveURL(/#\/audit\/tasks\?q=task%3D12%20$/);
  await expect(page.getByLabel("關鍵字")).toHaveValue("task=12 ");
  // 使用者建立的任務沒有 GitLab 連結
  await page.goto("/#/tasks");
  await page.getByRole("button", { name: "整理 roadmap" }).click();
  await expect(page.getByRole("complementary", { name: "詳細" }).getByRole("link", { name: "GitLab" })).toHaveCount(0);
  await done();
});

test("設定：說明 (hover、focus 顯示)、使用統計在 Claude Code 分組、學習模式 (在篩選之上、勾選加入、全部捨棄要確認、開始失敗時重新讀取)、登出其他 session、登入紀錄", async ({ page, browser }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/settings/agent");
  const card = page.getByRole("region", { name: "Claude Code" });
  await expect(card).toContainText("傳送使用統計");
  const tip = page.locator("#set-agent-telemetry-help");
  await expect(tip).toBeHidden();
  await card.getByRole("button", { name: "說明" }).hover();
  await expect(tip).toBeVisible();
  await expect(tip).toContainText("預設關閉");
  await page.mouse.move(0, 0);
  await expect(tip).toBeHidden();
  await card.getByRole("button", { name: "說明" }).focus();
  await expect(tip).toBeVisible();
  // 每一列都有說明
  await page.goto("/#/settings/gitlab");
  expect(await page.locator(".frow").count()).toBe(await page.locator(".frow .set-info").count());

  await page.goto("/#/settings/packages");
  const learn = page.getByRole("region", { name: "學習模式" });
  await expect(learn).toContainText("已結束，待勾選");
  // 在篩選列之上，與 auto 同一種狀態列
  expect(await learn.evaluate((e) => !!(e.compareDocumentPosition(document.querySelector(".filters")!) & Node.DOCUMENT_POSITION_FOLLOWING))).toBe(true);
  await expect(learn.locator(".stbar")).toHaveCount(1);
  await learn.getByRole("button", { name: "檢視" }).click();
  // 沒勾選時「加入」停用；「全部捨棄」是次要按鈕，要確認，取消時不送出
  await expect(learn.getByRole("button", { name: "加入", exact: true })).toBeDisabled();
  await expect(learn.getByRole("button", { name: "全部捨棄" })).not.toHaveClass(/pri/);
  await learn.getByRole("button", { name: "全部捨棄" }).click();
  const discard = page.getByRole("dialog", { name: "全部捨棄" });
  await expect(discard).toContainText("無法復原");
  await discard.getByRole("button", { name: "取消" }).click();
  expect((await (await page.request.get("/__e2e/lists")).json()).learnApplied).toEqual([]);
  await learn.getByRole("checkbox").first().check();
  const apply = page.waitForRequest((r) => r.url().endsWith("/api/learn/apply"));
  await learn.getByRole("button", { name: "加入 1 個" }).click();
  expect((await apply).postDataJSON()).toEqual({ packages: [{ ecosystem: "npm", name: "loose-envify" }] });
  await expect(learn).toContainText("學習模式 關閉");
  await learn.getByRole("button", { name: "開始" }).click();
  const dlg = page.getByRole("dialog", { name: "開始學習模式" });
  await expect(dlg).toContainText("期間內 agent 可以下載任何");
  await expect(dlg.locator(".lz-warn")).toBeVisible();
  await expect(dlg).toContainText("分鐘 (1–60)");
  await dlg.getByLabel("分鐘").fill("61");
  await dlg.getByRole("button", { name: "確認開始" }).click();
  await expect(dlg).toContainText("1 到 60 分鐘");
  await expect(dlg.locator(".lz-end")).toHaveText("");
  // 部分失敗 (已開始，但重啟 portia 失敗)：顯示錯誤，狀態列重新讀取為進行中
  await dlg.getByLabel("分鐘").fill("59");
  await dlg.getByRole("button", { name: "確認開始" }).click();
  await expect(dlg).toContainText("restarting portia failed");
  await expect(learn).toContainText("學習模式 進行中");
  await dlg.getByRole("button", { name: "取消" }).click();
  await page.request.get("/__e2e/reset");

  // 另一個瀏覽器也登入
  const other = await browser.newPage();
  await login(other);
  await page.goto("/#/settings/webui");
  const sessions = page.getByRole("region", { name: "Session" });
  await expect(sessions).toContainText("這個瀏覽器");
  await expect(sessions.locator(".frow-k").filter({ hasText: "其他" }).first()).toBeVisible();
  await sessions.getByRole("button", { name: "登出其他 session" }).click();
  await expect(sessions.locator(".frow-k").filter({ hasText: "其他" })).toHaveCount(0);
  await other.goto("/#/tasks");
  await expect(other.getByRole("button", { name: "登入" })).toBeVisible();
  // 登入紀錄：表格 (時間、事件中文名、帳號)，不顯示原始 key=value
  const logins = page.getByRole("region", { name: "登入紀錄" });
  await expect(logins.locator("thead th")).toHaveText(["時間", "事件", "帳號"]);
  await expect(logins.locator("tbody tr").nth(0).locator("td").nth(1)).toHaveText("登入");
  await expect(logins.locator("tbody tr").nth(1).locator("td").nth(1)).toHaveText("登出其他 session ×2");
  await expect(logins.locator("tbody tr").nth(2).locator("td").nth(1)).toHaveText("登入失敗");
  await expect(logins.locator("tbody tr").nth(2).locator("td").nth(2)).toHaveText("mallory");
  await expect(logins).not.toContainText("via=");
  await done();
});

// 截圖 (URAN_SHOTS 指定輸出資料夾時)：每個新頁面，淺色與深色，deviceScaleFactor 2
test.describe("截圖", () => {
  test.skip(!env.URAN_SHOTS, "URAN_SHOTS 未設定");
  test.use({ deviceScaleFactor: 2, viewport: { width: 1440, height: 900 } });
  test.setTimeout(120_000);
  const pages: [string, string, ((p: Page) => Promise<void>) | null][] = [
    ["overview", "#/", null],
    ["system", "#/system", null],
    ["system-log", "#/system", async (p) => p.getByRole("button", { name: "egress", exact: true }).click()],
    ["agents", "#/agents", null],
    ["agents-todo", "#/agents", async (p) => p.getByRole("button", { name: "main 的詳細" }).click()],
    ["settings-gitlab", "#/settings/gitlab", async (p) => p.locator(".frow", { hasText: "相關 MR 上限" }).scrollIntoViewIfNeeded()],
    ["agents-cmd", "#/agents", async (p) => {
      await p.getByRole("button", { name: "main 的詳細" }).click();
      await p.getByRole("complementary", { name: "詳細" }).locator("tbody tr").first().getByRole("button").click();
    }],
    ["agents-auto-start", "#/agents", async (p) => p.locator(".ag-auto").getByRole("button", { name: "啟動" }).click()],
    ["audit-summary", "#/audit/summary", null],
    ["audit-host", "#/audit/host", null],
    ["audit-tools", "#/audit/tools", null],
    ["audit-hosts", "#/audit/hosts", null],
    ["audit-packages", "#/audit/packages", null],
    ["task-detail", "#/tasks", async (p) => p.getByRole("button", { name: "MR !34 review: 修正登入流程" }).click()],
    ["settings-info", "#/settings/agent", async (p) => p.getByRole("region", { name: "Claude Code" }).getByRole("button", { name: "說明" }).hover()],
    ["settings-learn", "#/settings/packages", null],
    ["settings-learn-review", "#/settings/packages", async (p) => {
      await p.getByRole("region", { name: "學習模式" }).getByRole("button", { name: "檢視" }).click();
      await p.getByRole("region", { name: "學習模式" }).getByRole("checkbox").first().check();
    }],
    ["settings-learn-discard", "#/settings/packages", async (p) => {
      await p.getByRole("region", { name: "學習模式" }).getByRole("button", { name: "檢視" }).click();
      await p.getByRole("region", { name: "學習模式" }).getByRole("button", { name: "全部捨棄" }).click();
    }],
    ["settings-webui", "#/settings/webui", null],
  ];
  for (const scheme of ["light", "dark"] as const) {
    test(`新頁面 (${scheme})`, async ({ page }) => {
      await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
      await login(page);
      for (const [name, route, act] of pages) {
        await page.goto(`/${route}`);
        // 同一個 hash 不會重新載入：重新整理，從乾淨的狀態截圖
        await page.reload();
        await page.waitForLoadState("networkidle");
        if (act) await act(page);
        await page.waitForTimeout(300);
        await page.screenshot({ path: `${env.URAN_SHOTS}/${name}-${scheme}.png` });
      }
    });
  }
});
