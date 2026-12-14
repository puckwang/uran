// 系統、總覽、Agent 資源與 auto、稽核頁、任務詳情、設定說明、學習模式、session 的 E2E。
// 假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Page } from "@playwright/test";
import { settle, track } from "./settle";

const env = (globalThis as { process?: { env: Record<string, string | undefined> } }).process?.env ?? {};

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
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

test.beforeEach(({ page }) => track(page));

test("系統：每個容器的狀態 (中文)、CPU (占全部 CPU) 與 RAM 長條 (≥ 80% 黃、≥ 90% 紅)、Swap 只有 agent、log 面板 (隱藏次要欄)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.getByRole("navigation", { name: "主要" }).getByRole("link", { name: "系統" }).click();
  await expect(page.locator("main h1")).toHaveText("系統");
  const rows = page.locator("table.sys-grid tbody tr");
  await expect(rows).toHaveCount(8);
  const row = (name: string) => rows.filter({ has: page.getByRole("button", { name, exact: true }) });
  const agent = row("agent");
  // 4 核、單核 183.5% → 占全部 CPU 45.9% (數字與長條同一個基準)
  await expect(agent).toContainText("45.9%");
  await expect(agent).toContainText("執行中");
  await expect(page.locator("table.sys-grid")).not.toContainText("running");
  await expect(agent).toContainText("512 MiB / 2.0 GiB");
  // agent RAM 6.9 / 8 GiB = 86% → 黃；portia 7.3 / 7.6 = 96% → 紅；egress 低 → 一般
  await expect(agent.locator(".ch-bar").nth(1)).toHaveClass(/ch-warn/);
  await expect(row("portia").locator(".ch-bar").nth(1)).toHaveClass(/ch-bad/);
  await expect(row("egress").locator(".ch-bar").nth(1)).toHaveClass(/ch-ok/);
  // Swap 只有 agent (其他為 —)；截斷的 Port 有 title
  await expect(row("egress").locator("td").nth(4)).toHaveText("—");
  await expect(row("egress").locator("td").nth(7)).toHaveAttribute("title", "3128/tcp");
  // 每個服務的說明：hover 或鍵盤 focus 顯示
  const tip = row("egress").getByRole("tooltip");
  await expect(tip).toBeHidden();
  await row("egress").getByRole("button", { name: "egress 的說明" }).hover();
  await expect(tip).toBeVisible();
  await expect(tip).toHaveText("對外連線的 proxy (Squid)，依 Environment 的網域白名單放行，並記錄連線");
  await page.mouse.move(0, 0);
  await expect(tip).toBeHidden();
  await row("portia").getByRole("button", { name: "portia 的說明" }).focus();
  await expect(row("portia").getByRole("tooltip")).toBeVisible();
  await expect(row("portia").getByRole("button", { name: "portia 的說明" })).toHaveAccessibleDescription("套件 proxy (npm、NuGet、PyPI)，依白名單下載並記錄");
  await expect(row("agent").locator("[role=tooltip]")).toContainText("Claude Code 在這裡執行");
  // 長條以 SVG 屬性設定長度 (沒有 style 屬性)
  expect(await page.locator("main [style]").count()).toBe(0);
  await row("egress").getByRole("button", { name: "egress", exact: true }).click();
  const blade = page.getByRole("complementary", { name: "詳細" });
  await expect(blade).toContainText("Log · egress");
  // 表格：新的在上、本地時間、來源欄；沒有時間的行顯示「—」
  const logRows = blade.locator("table.sys-log tbody tr");
  await expect(logRows.first()).toContainText("egress line 40");
  await expect(blade.locator("table.sys-log")).toContainText("egress line 4 token=[secret]");
  await expect(logRows.first().locator("td").nth(1)).toHaveText("egress-1");
  await expect(logRows.first().locator("td").first()).toHaveText(/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/);
  await expect(logRows.last().locator("td").first()).toHaveText("—");
  // 長行在訊息欄內換行：列高隨內容，各列不重疊、不超出面板
  const long = logRows.filter({ hasText: "egress line 6 " });
  const box = (await long.boundingBox())!;
  expect(box.height).toBeGreaterThan(60);
  const next = (await logRows.filter({ hasText: "egress line 5" }).first().boundingBox())!;
  expect(next.y).toBeGreaterThanOrEqual(box.y + box.height - 1);
  expect(await blade.locator("table.sys-log").evaluate((t) => t.scrollWidth <= t.parentElement!.clientWidth + 1)).toBe(true);
  // log 面板 (寬) 開啟時左側只留服務與狀態，表格不超出
  await expect(page.locator("table.sys-grid th.sys-opt").first()).toBeHidden();
  await expect(page.locator("table.sys-grid th.sys-col-bar").first()).toBeHidden();
  const wrap = page.locator(".has-blade .tablewrap");
  expect(await wrap.evaluate((e) => e.scrollWidth <= e.clientWidth + 1)).toBe(true);
  const req = page.waitForRequest((r) => /\/api\/logs\?service=egress&lines=500$/.test(r.url()));
  await blade.getByRole("combobox", { name: "行數" }).click();
  await page.getByRole("option", { name: "500 行" }).click();
  await req;
  // Auto、Daemon 的 log 移到稽核紀錄；轉送移到 Environment
  await expect(page.getByRole("toolbar", { name: "操作" }).getByRole("button")).toHaveText(["重新整理"]);
  await expect(page.getByRole("button", { name: /log/ })).toHaveCount(0);
  await expect(page.getByRole("region", { name: "轉送" })).toHaveCount(0);
  await done();
});

test("總覽：頂端列、待處理的動作、系統的堆疊長條與分組、任務的密集長條、Agent 的活動、各清單的篩選；分頁標題有待核准數", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await expect(page).toHaveTitle("(1) 總覽 · uran");
  await expect(page.locator("main a.more")).toHaveCount(0);
  await expect(page.getByRole("link", { name: "全部" })).toHaveCount(0);
  // 預設顯示的 widget，順序依定案
  await expect(page.locator(".wh h2 .ov-title")).toHaveText(["處理序列", "完成序列", "系統", "任務", "安全事件", "Agent", "Repo", "Review 進度", "Supervisor", "GitLab", "網路", "Logs"]);
  // 頂端列 (不是 widget)：狀態、配額、更新、時間範圍、自訂
  const top = page.locator(".ovtop");
  // 已完成、已失敗為時間範圍內的合計 (任務趨勢)
  await expect(top.locator(".bd-state")).toHaveText(["等待中 2", "處理中 1", "待核准 1", /^已完成 \d+$/, /^已失敗 \d+$/]);
  // 點狀態：在側邊欄列出該狀態的任務
  await top.getByRole("button", { name: /^待核准/ }).click();
  const statusSide = page.getByRole("complementary", { name: "詳細" });
  await expect(statusSide.getByRole("heading", { level: 2 })).toHaveText("待核准");
  await expect(statusSide.getByRole("link", { name: /^#12/ })).toHaveAttribute("href", "#/?task=12");
  await page.keyboard.press("Escape");
  await expect(top.locator(".ov-quota .ov-q")).toHaveText(["5 小時42%", "每週87%"]);
  // 立即更新：只有 icon 轉一次，結束後回到原樣 (整個按鈕不轉)
  const refresh = top.getByRole("button", { name: "立即更新" });
  await refresh.click();
  await expect(refresh).toHaveClass("ov-refresh");
  expect(await refresh.evaluate((b) => getComputedStyle(b).animationName)).toBe("none");
  // 待處理：頂列的鈴鐺 (數量；有嚴重的為紅)，點開為清單；誘餌檔 (紅，不能略過)、配額、設定類提醒
  const bell = page.getByRole("banner").getByRole("button", { name: /^待處理/ });
  await expect(bell).toHaveAccessibleName("待處理 6 項");
  await expect(bell.locator(".bell-cnt.bad")).toHaveText("6");
  await bell.click();
  await expect(bell).toHaveAttribute("aria-expanded", "true");
  const alerts = page.getByRole("region", { name: "待處理" });
  await expect(alerts.locator(".bell-list li .bell-t")).toHaveText([/^sandbox 讀取誘餌/, /^2 個 Environment 容器的設定已變更/, /^訂閱配額每週已用 87%/, /^Agent image 已建置 9 天/, /^1 個設定變更待確認/, /^套件學習已結束，待勾選加入/]);
  await expect(alerts.locator("a.apb")).toHaveText(["查看", "套用", "查看", "確認", "勾選"]);
  // 嚴重度用 ! 圖示 (紅為嚴重、黃為注意)，有時間的顯示時間
  await expect(alerts.locator(".sev.bad")).toHaveCount(1);
  await expect(alerts.locator(".bell-list li").first().locator(".bell-time")).toHaveText(/^\d{2}:\d{2}$/);
  await expect(alerts.locator(".bell-list li").first().getByRole("button", { name: /^略過/ })).toHaveCount(0);
  // Esc 關閉，焦點回到鈴鐺
  await page.keyboard.press("Escape");
  await expect(alerts).toBeHidden();
  await expect(bell).toBeFocused();
  // 系統：CPU、RAM、HDD、Swap 各一條堆疊長條 (沒有圓餅)，下方依 Environment 分組
  const sys = page.getByRole("region", { name: "系統" });
  await expect(sys.locator("figure.ch-pie")).toHaveCount(0);
  await expect(sys.locator(".ov-meter-h b")).toHaveText(["CPU", "RAM", "HDD", "Swap"]);
  // HDD 365 / 500 GiB = 73%；Swap 512 MiB / 2 GiB = 25%
  await expect(sys.locator(".ov-meter").nth(2)).toContainText("73%");
  await expect(sys.locator(".ov-meter").nth(2)).toContainText("365 GiB / 主機 500 GiB");
  await expect(sys.locator(".ov-meter").nth(3)).toContainText("25%");
  // CPU 的長條依 Agent (同一個 Environment 同色系的不同深淺)、容器本身、uran 其他容器、系統分段
  const cpuBar = sys.locator(".ov-meter").first();
  await expect(cpuBar.locator("rect.k-e0-a0")).toHaveCount(1);
  await expect(cpuBar.locator("rect.k-e0-a1")).toHaveCount(1);
  await expect(cpuBar.locator("rect.k-uran")).toHaveCount(1);
  // 系統 = 整台 240.0% − 容器的合計 190.2% (main 152 + auto-1 31.5 + 容器本身 0 + 其他 6.7) = 49.8%，占 4 核 (400%) 的 12.45% → 12%
  await expect(cpuBar.locator("rect.k-sys")).toHaveCount(1);
  await expect(sys.locator(".ov-envs tr.grp", { hasText: "系統" })).toContainText("12%");
  // 收合時列出子項的顏色對應
  await sys.getByRole("button", { name: "收合 default" }).click();
  await expect(sys.locator(".ov-envs tr.lgr")).toContainText("main");
  await sys.getByRole("button", { name: "展開 default" }).click();
  // 4 核、main 單核 152% → 38.0%
  const mainRow = sys.locator(".ov-envs tr.sub").filter({ hasText: "main" });
  // 依 demo：表格的 CPU 為占全部 CPU 的整數百分比
  await expect(mainRow).toContainText("38%");
  await expect(mainRow).toContainText("2.4 GiB");
  // Swap：Agent 為程序的 VmSwap 合計，容器本身 = 512 − 128 MiB
  await expect(mainRow.locator("td").last()).toHaveText("128 MiB");
  await expect(sys.locator(".ov-envs tr.sub").filter({ hasText: "容器本身" }).first().locator("td").last()).toHaveText("384 MiB");
  // Environment 群組可收合
  await sys.getByRole("button", { name: "收合 default" }).click();
  await expect(sys.locator(".ov-envs tr.sub").filter({ hasText: "main" })).toHaveCount(0);
  await sys.getByRole("button", { name: "展開 default" }).click();
  // 狀態取最嚴重的用量 (RAM 90% 超過 85%)
  await expect(sys.locator(".wh .tipb.bad")).toHaveAttribute("data-tip", "用量過高");
  // 滑過長條：趨勢與圖例
  await sys.locator(".ov-meter").first().hover();
  await expect(sys.locator(".ov-meter").first().locator(".hovercard")).toBeVisible();
  await expect(sys.locator(".ov-meter").first().locator(".ov-spark polyline").first()).toBeAttached();
  // 門檻在齒輪調整：警示門檻調到 95 以上後 RAM 90% 不再是「用量過高」
  await sys.getByRole("button", { name: "系統 設定" }).click();
  await page.getByRole("dialog").getByLabel("警示門檻 (%)").fill("99");
  await page.getByRole("dialog").getByLabel("提醒門檻 (%)").fill("95");
  await page.keyboard.press("Escape");
  await expect(sys.locator(".wh .st")).toHaveCount(0);
  // Agent：Environment、模型、活動 (hook 回報)；reviewer 執行 20 分、完成 4 失敗 1、活動條最後一格是 tool 失敗
  const ag = page.getByRole("region", { name: "Agent" });
  const rev = ag.locator("tbody tr").filter({ hasText: "reviewer" });
  await expect(rev).toContainText("20 分");
  await expect(rev.locator(".c-bad").first()).toHaveText("/ 1");
  await expect(rev.locator(".ov-strip rect.c-bad-f")).toHaveCount(1);
  await expect(ag.locator("tbody tr").filter({ hasText: "main" })).toContainText("38% · 2.4 GiB");
  await expect(ag.locator("thead .ov-lgs")).toHaveText("有活動等待核准tool 失敗");
  // 任務：密集長條 (60 格中有資料的才畫)、待核准可直接處理、顯示等了多久
  const trend = page.getByRole("region", { name: "任務" });
  expect(await trend.locator(".ov-trend g").count()).toBeGreaterThan(20);
  await expect(trend.locator(".ov-trend rect.c-data-f").first()).toBeAttached();
  await expect(trend.locator(".ov-aplist li").first()).toContainText("main");
  await expect(trend.locator(".ov-aplist li").first()).toContainText(/等 \d+ 分/);
  // 安全事件：類型篩選與搜尋
  const sec = page.getByRole("region", { name: "安全事件" });
  await expect(sec.locator("tbody tr")).toHaveCount(5);
  // 停止失敗 (紅、! 說明)；監看失敗：處置為「未監看」，原因在 ! 裡 (不直接顯示)；登入失敗加次數
  await expect(sec.locator("tbody tr").filter({ hasText: "停止失敗" }).locator(".tipb.bad")).toHaveCount(1);
  const unwatched = sec.locator("tbody tr").filter({ hasText: "誘餌監看失敗" });
  await expect(unwatched).toContainText("未監看");
  await expect(unwatched).not.toContainText("onerror");
  await expect(unwatched.locator(".tipb")).toHaveAttribute("data-tip", /onerror/);
  await expect(sec.locator("tbody tr").filter({ hasText: "mallory" })).toContainText("mallory ×3");
  await sec.getByRole("searchbox").fill("mallory");
  await expect(sec.locator("tbody tr")).toHaveText([/登入失敗.*mallory.*拒絕/]);
  // 搜尋比對畫面上的文字 (處置)
  await sec.getByRole("searchbox").fill("擋下");
  await expect(sec.locator("tbody tr")).toHaveCount(1);
  await sec.getByRole("searchbox").fill("未監看");
  await expect(sec.locator("tbody tr")).toHaveCount(1);
  // GitLab：類型計數與篩選
  const gl = page.getByRole("region", { name: "GitLab" });
  await expect(gl.locator(".ov-sum")).toContainText("Issue 1");
  await expect(gl.locator(".ov-sum")).toContainText("API 2 分前");
  // 中文的操作名稱；篩選後顯示「n / 總數 筆」
  await expect(gl.locator("tbody")).toContainText("讀取討論");
  await gl.getByRole("searchbox").fill("group/web");
  await expect(gl.locator("tbody tr")).toHaveCount(1);
  await expect(gl.locator(".ov-lf")).toContainText("1 / 5 筆");
  // 失敗的列以 ! 圖示說明原因
  await expect(gl.locator("tbody tr").first().locator(".tipb.bad")).toHaveCount(1);
  await gl.getByRole("searchbox").fill("nothing-matches");
  await expect(gl.locator("tbody")).toContainText("沒有符合的項目");
  // Repo：mirror 與 agent 登記的 repo
  const repo = page.getByRole("region", { name: "Repo" });
  await expect(repo.locator("tbody tr").filter({ hasText: "mirror" })).toHaveCount(2);
  await expect(repo.locator("tbody tr").filter({ hasText: "gitlab/group/app/1/repo" })).toContainText("main");
  // 狀態：未推送的 commit 數 (reflog)、未提交的變更 (index)；路徑不截斷；最後更新為相對時間
  await expect(repo.locator("tbody tr").filter({ hasText: "gitlab/group/app/1/repo" }).locator("td").last()).toHaveText("1 個未推送 commit");
  await expect(repo.locator("tbody tr").filter({ hasText: "gitlab/group/app/2/repo" }).locator("td").last()).toHaveText("有未提交的變更");
  await expect(repo.locator("tbody tr").filter({ hasText: "gitlab/group/app/1/repo" })).toContainText("1 小時前");
  // Logs：預設全部服務，新的在前，有服務欄
  const logs = page.getByRole("region", { name: "Logs" });
  await expect(logs.getByRole("combobox", { name: "服務" })).toContainText("全部");
  const svcs = await logs.locator("tbody tr td:nth-child(2)").allTextContents();
  expect(new Set(svcs).size).toBeGreaterThan(1);
  // 標題在側邊欄開啟完整內容，再到該頁
  await sys.locator(".ov-title").click();
  const blade = page.getByRole("complementary", { name: "詳細" });
  await expect(blade.getByRole("heading")).toHaveText("系統");
  await blade.getByRole("link", { name: /^開啟.*頁/ }).click();
  await expect(page).toHaveURL(/#\/system$/);
  await done();
});

test("總覽：workspace 在另一個磁碟時 HDD 分兩條 (資料目錄、workspace)", async ({ page }) => {
  const done = await guard(page);
  await page.route("**/api/system", async (route) => {
    const res = await route.fetch({ headers: { ...(await route.request().allHeaders()), "sec-fetch-site": "same-origin" } });
    const body = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...body, ws_disk_total: 1024 ** 4, ws_disk_used: 0.9 * 1024 ** 4 } });
  });
  // 串流推送的是假伺服器原本的資料 (沒有改過)：這個測試只看 GET 的結果
  await page.route("**/api/stream", (route) => route.fulfill({ status: 200, contentType: "text/event-stream", body: "" }));
  await login(page);
  const sys = page.getByRole("region", { name: "系統" });
  const hdd = sys.locator(".ov-meter").filter({ hasText: "HDD" });
  await expect(hdd).toHaveCount(2);
  await expect(hdd.nth(0)).toContainText("365 GiB / 資料目錄 500 GiB");
  await expect(hdd.nth(1)).toContainText("922 GiB / workspace 1.0 TiB");
  await done();
});

test("Agent：卡片的狀態 (關閉、卡住的任務)、Environment、Auto 開啟 (警示、分鐘數、結束時間) 與停止、全部停止、任務剩餘時間；點卡片看程序", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/agents");
  const card = (name: string) => page.locator(".acard").filter({ has: page.getByRole("heading", { name, exact: true }) });
  // reviewer：沒有 session、Auto 關閉，claim 中的任務沒有程序
  await expect(card("reviewer").locator(".ah .chip")).toHaveText("關閉");
  await expect(card("reviewer").locator(".ag-stuck")).toHaveText("卡住的任務 #15");
  await expect(card("reviewer").locator(".ag-env")).toHaveText("web");
  await expect(card("reviewer").locator(".ag-autorow")).toContainText("Auto 關閉");
  // auto-1：Auto 開啟中 (剩餘時間)、任務剩餘時間 (中性色)
  await expect(card("auto-1").locator(".ag-autorow")).toContainText(/Auto 開啟\s*剩餘 (19|20) 分/);
  await expect(card("auto-1").locator(".ag-usage .ag-left")).toHaveText("6 分");
  await expect(card("auto-1").locator(".ag-usage .ag-left")).not.toHaveClass(/warn/);
  // 開啟 reviewer 的 Auto
  await card("reviewer").getByRole("button", { name: "開啟 reviewer 的 Auto" }).click();
  const dlg = page.getByRole("dialog", { name: "開啟 reviewer 的 Auto" });
  // 警示一句話；事實一列一項 (沒有括號)；GitLab 就緒時沒有額外的提醒
  await expect(dlg.locator(".lz-warn")).toHaveText("期間內 reviewer 會無人看管地執行任務。");
  await expect(dlg.locator(".risk-facts dt")).toHaveText(["處理的任務", "同時執行", "Tool 權限", "核准"]);
  await expect(dlg.locator(".risk-facts dd")).toHaveText(["指定給 reviewer 或符合它的 1 條規則", "最多 1 個任務，每個 15 分鐘", "「ask」視為拒絕，因為無人可詢問", "需要核准的操作仍要你核准"]);
  await expect(dlg.locator(".risk-note")).toHaveCount(0);
  await expect(dlg.getByLabel("分鐘")).toHaveValue("30");
  await expect(dlg).toContainText("分鐘 (1–1440)");
  await expect(dlg.locator(".lz-end")).toHaveText(/^將於 (\d{2}\/\d{2} )?\d{2}:\d{2} 結束$/);
  await dlg.getByLabel("分鐘").fill("1441");
  await dlg.getByRole("button", { name: "確認開啟" }).click();
  await expect(dlg).toContainText("1 到 1440 分鐘");
  await dlg.getByLabel("分鐘").fill("45");
  const start = page.waitForRequest((r) => r.url().endsWith("/api/auto/start") && r.method() === "POST");
  await dlg.getByRole("button", { name: "確認開啟" }).click();
  expect((await start).postDataJSON()).toEqual({ agent: "reviewer", minutes: 45 });
  await expect(page.getByRole("status").filter({ hasText: "已開啟 reviewer 的 Auto" })).toBeVisible();
  await expect(card("reviewer").locator(".ah .chip")).toHaveText("閒置");
  await expect(card("reviewer").locator(".ag-stuck")).toHaveCount(0);
  await expect(card("reviewer").locator(".ag-autorow")).toContainText(/剩餘 (44|45) 分/);
  // 停止一個
  const stop = page.waitForRequest((r) => r.url().endsWith("/api/auto/stop"));
  await card("reviewer").getByRole("button", { name: "停止 reviewer 的 Auto" }).click();
  expect((await stop).postDataJSON()).toEqual({ agent: "reviewer" });
  await expect(card("reviewer").locator(".ah .chip")).toHaveText("關閉");
  // 全部停止 (確認後送出 {})
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "全部停止" }).click();
  const all = page.waitForRequest((r) => r.url().endsWith("/api/auto/stop"));
  await page.getByRole("dialog", { name: "全部停止" }).getByRole("button", { name: "全部停止" }).click();
  expect((await all).postDataJSON()).toEqual({});
  await expect(card("auto-1").locator(".ag-autorow")).toContainText("Auto 關閉");
  await expect(page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "全部停止" })).toBeDisabled();

  const main = card("main");
  await expect(main).toContainText("背景程序");
  await expect(card("reviewer").locator(".ch-bar")).toHaveCount(0);
  await expect(main.locator(".ag-bg")).toHaveText("2");
  await main.getByRole("link", { name: "main 的詳細" }).click();
  await expect(page).toHaveURL(/#\/agents\/main$/);
  const blade = page.getByRole("region", { name: "程序" });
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
  await page.request.get("/__e2e/reset");
  await done();
});

test("Agent：新增、編輯設定 (Environment、並行數、規則)、CLAUDE.md 與 Tool 權限", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/agents");
  await page.getByRole("button", { name: "新增 Agent" }).click();
  const dlg = page.getByRole("dialog", { name: "新增 Agent" });
  await dlg.getByLabel("名稱", { exact: true }).fill("Bad Name");
  await dlg.getByRole("button", { name: "新增" }).click();
  await expect(dlg).toContainText("小寫英文字母開頭");
  await dlg.getByLabel("名稱", { exact: true }).fill("docs");
  await dlg.getByRole("combobox", { name: "Environment" }).click();
  await page.getByRole("option", { name: "web", exact: true }).click();
  const create = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await dlg.getByRole("button", { name: "新增" }).click();
  expect((await create).postDataJSON()).toEqual({ name: "docs", environment: "web", concurrency: 1, task_minutes: 15, rules: [], model: null, permission_mode: null, supervises: [], supervisors: [], coordinates: [] });
  await expect(page.getByRole("status").filter({ hasText: "已新增 docs" })).toBeVisible();
  const card = page.locator(".acard").filter({ has: page.getByRole("heading", { name: "docs", exact: true }) });
  // 建立後直接開 Agent 的頁面 (位置：Agent › docs)
  await expect(page).toHaveURL(/#\/agents\/docs$/);
  await expect(page.locator("main h1")).toHaveText("docs");
  await expect(page.getByRole("navigation", { name: "位置" }).getByRole("link", { name: "Agent" })).toHaveAttribute("href", "#/agents");
  const blade = page.locator("main");
  const toolbar = page.getByRole("toolbar", { name: "操作" });
  const form = blade.getByRole("form", { name: "Agent 設定" });
  // 儲存按鈕在表單底部右側，名稱標明範圍；操作列只有整頁的動作
  const saveAgent = form.getByRole("button", { name: "儲存 Agent 設定" });
  await expect(toolbar.getByRole("button")).toHaveText(["開啟 Auto", "新對話", "改名", "刪除 Agent", "重新整理"]);
  await expect(form.getByRole("button").last()).toHaveText("儲存 Agent 設定");
  const formBox = (await form.boundingBox())!;
  const rulesBox = (await form.getByRole("region", { name: "Auto 規則" }).boundingBox())!;
  const saveBox = (await saveAgent.boundingBox())!;
  expect(saveBox.y).toBeGreaterThanOrEqual(rulesBox.y + rulesBox.height);
  expect(Math.abs(formBox.x + formBox.width - (saveBox.x + saveBox.width))).toBeLessThan(2);
  // 沒有修改時停用
  await expect(saveAgent).toBeDisabled();
  await form.getByLabel("並行數 (1–4)", { exact: true }).fill("5");
  await expect(saveAgent).toBeEnabled();
  await saveAgent.click();
  await expect(form).toContainText("1 到 4");
  await form.getByLabel("並行數 (1–4)", { exact: true }).fill("2");
  await form.getByLabel("每個任務 (分鐘，1–120)").fill("30");
  await form.getByRole("button", { name: "新增規則" }).click();
  const rule = form.getByRole("group", { name: "規則 1" });
  await rule.getByLabel("Issue").check();
  await rule.getByLabel(/^專案/).fill("group/app\n42");
  await rule.getByLabel(/^群組/).fill("team");
  // permission mode：選單不含 bypassPermissions
  await form.getByRole("combobox", { name: "Permission mode" }).click();
  await expect(page.getByRole("option")).toHaveText(["沿用 settings.json", "default (每次詢問)", "acceptEdits (自動接受編輯)", "plan (只規劃不修改)", "auto (分類器判斷)", "dontAsk (未允許的一律拒絕)"]);
  await page.getByRole("option", { name: "acceptEdits (自動接受編輯)" }).click();
  const save = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await saveAgent.click();
  expect((await save).postDataJSON()).toEqual({ name: "docs", environment: "web", concurrency: 2, task_minutes: 30, rules: [{ kinds: ["mr", "issue"], projects: ["group/app", "42"], groups: ["team"] }], model: null, permission_mode: "acceptEdits", supervises: [], supervisors: [], coordinates: [] });
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已儲存 Agent 設定" })).toBeVisible();
  // 儲存後重新讀取，回到停用
  await expect(saveAgent).toBeDisabled();
  // 規則沒有任務類型：前端擋下
  await rule.getByLabel("MR").uncheck();
  await rule.getByLabel("Issue").uncheck();
  await saveAgent.click();
  await expect(form).toContainText("規則 1：至少選一種任務類型");
  await rule.getByRole("button", { name: "移除" }).click();
  await expect(form.getByRole("group", { name: "規則 1" })).toHaveCount(0);
  // CLAUDE.md
  const memory = blade.getByRole("region", { name: "CLAUDE.md" });
  await expect(memory).toContainText("Agent 自己也可能修改");
  await memory.getByRole("textbox").fill("# docs\n\n- 只改文件");
  const file = page.waitForRequest((r) => r.url().endsWith("/api/agents/file"));
  await memory.getByRole("button", { name: "儲存 CLAUDE.md" }).click();
  // 帶開頁時內容的 SHA-256 (空檔案)
  expect((await file).postDataJSON()).toEqual({ name: "docs", file: "memory", text: "# docs\n\n- 只改文件", base: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855" });
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已儲存 CLAUDE.md" })).toBeVisible();
  await expect(memory.getByRole("button", { name: "儲存 CLAUDE.md" })).toBeDisabled();
  // 開頁之後 Agent 自己改了檔案：儲存被拒絕，不蓋掉 Agent 的修改
  await page.request.get(`/__e2e/agent-file?name=docs&file=memory&text=${encodeURIComponent("# agent 改的")}`);
  await memory.getByRole("textbox").fill("# docs\n\n- 第二版");
  await memory.getByRole("button", { name: "儲存 CLAUDE.md" }).click();
  await expect(page.locator("#toasts").getByRole("alert")).toContainText("檔案在開頁之後被改過");
  await page.reload();
  await expect(page.locator("main h1")).toHaveText("docs");
  await expect(blade.getByRole("region", { name: "CLAUDE.md" }).getByRole("textbox")).toHaveValue("# agent 改的");
  await memory.getByRole("textbox").fill("# docs\n\n- 只改文件");
  await memory.getByRole("button", { name: "儲存 CLAUDE.md" }).click();
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已儲存 CLAUDE.md" })).toBeVisible();
  // Tool 權限：前端檢查 JSON；伺服器拒絕 permissions 以外的欄位
  const perm = blade.getByRole("region", { name: "Tool 權限" });
  await expect(perm).toContainText("「ask」視為拒絕");
  await perm.getByRole("textbox").fill("{ not json");
  await perm.getByRole("button", { name: "儲存 Tool 權限" }).click();
  await expect(perm).toContainText("不是有效的 JSON");
  await perm.getByRole("textbox").fill('{ "hooks": {} }');
  await perm.getByRole("button", { name: "儲存 Tool 權限" }).click();
  await expect(page.locator("#toasts").getByRole("alert")).toContainText("only permissions");
  await perm.getByRole("textbox").fill('{ "permissions": { "deny": ["Bash(rm:*)"] } }');
  await perm.getByRole("button", { name: "儲存 Tool 權限" }).click();
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已儲存 Tool 權限" })).toBeVisible();
  // 瀏覽器的上一頁回到清單；再開一次讀到儲存的值；直接開網址 (重新載入) 也可以
  await page.goBack();
  await expect(page).toHaveURL(/#\/agents$/);
  await expect(card.locator(".ah .chip")).toHaveText("關閉");
  await card.getByRole("link", { name: "docs 的詳細" }).click();
  await expect(blade.getByLabel("並行數 (1–4)", { exact: true })).toHaveValue("2");
  await page.reload();
  await expect(page.locator("main h1")).toHaveText("docs");
  await expect(blade.getByRole("region", { name: "CLAUDE.md" }).getByRole("textbox")).toHaveValue("# docs\n\n- 只改文件");
  expect(await page.locator("main [style], aside [style]").count()).toBe(0);
  await page.request.get("/__e2e/reset");
  await done();
});

test("Supervisor：新增並分派 Agent (確認後建立、卡片標示)；Agent 頁改模型、設定 Supervisor (兩層前端擋下、新增監督先確認)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/agents");
  await page.getByRole("button", { name: "新增 Supervisor" }).click();
  const dlg = page.getByRole("dialog", { name: "新增 Supervisor" });
  // 已有同名的 Agent：前端擋下 (不覆蓋它的設定)
  await dlg.getByLabel("名稱", { exact: true }).fill("main");
  await dlg.getByRole("group", { name: "監督的 Agent" }).getByLabel("auto-1").check();
  await dlg.getByRole("button", { name: "新增" }).click();
  await expect(dlg).toContainText("已有同名的 Agent");
  await dlg.getByRole("group", { name: "監督的 Agent" }).getByLabel("auto-1").uncheck();
  await dlg.getByLabel("名稱", { exact: true }).fill("lead");
  // 沒有勾選：前端擋下
  await dlg.getByRole("button", { name: "新增" }).click();
  await expect(dlg).toContainText("至少勾選一個 Agent");
  const checks = dlg.getByRole("group", { name: "監督的 Agent" });
  await expect(checks.getByRole("checkbox")).toHaveCount(3);
  await checks.getByLabel("main").check();
  await checks.getByLabel("reviewer").check();
  await dlg.getByRole("button", { name: "新增" }).click();
  // 確認：列出新增的監督關係與 supervisor 能做的事
  const confirm = page.getByRole("dialog", { name: "新增 Supervisor" }).last();
  await expect(confirm).toContainText("lead → main");
  await expect(confirm).toContainText("lead → reviewer");
  await expect(confirm).toContainText("身分未認證");
  const create = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await confirm.getByRole("button", { name: "新增" }).click();
  expect((await create).postDataJSON()).toEqual({ name: "lead", environment: "default", concurrency: 1, task_minutes: 15, rules: [], model: null, permission_mode: null, supervises: ["main", "reviewer"], supervisors: [], coordinates: [] });
  await expect(page).toHaveURL(/#\/agents\/lead$/);
  const form = page.locator("main").getByRole("form", { name: "Agent 設定" });
  const sup = form.getByRole("region", { name: "監督" });
  await expect(sup.getByRole("group", { name: "監督的 Agent" }).getByRole("checkbox", { checked: true })).toHaveCount(2);
  // 模型：格式不對時前端擋下；清除監督不需要確認
  const saveAgent = form.getByRole("button", { name: "儲存 Agent 設定" });
  const modelSel = form.getByRole("combobox", { name: "模型" });
  await modelSel.click();
  await expect(page.getByRole("option")).toHaveText(["預設", "opus", "sonnet", "haiku", "其他 (輸入 model ID)"]);
  await page.getByRole("option", { name: "其他 (輸入 model ID)" }).click();
  await form.getByLabel("Model ID").fill("--help");
  await saveAgent.click();
  await expect(form).toContainText("小寫英數開頭");
  await modelSel.click();
  await page.getByRole("option", { name: "opus" }).click();
  await expect(form.getByLabel("Model ID")).toHaveCount(0);
  await sup.getByRole("group", { name: "監督的 Agent" }).getByLabel("reviewer").uncheck();
  const save = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await saveAgent.click();
  expect((await save).postDataJSON()).toMatchObject({ name: "lead", model: "opus", supervises: ["main"], supervisors: [] });
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已儲存 Agent 設定" })).toBeVisible();
  await expect(saveAgent).toBeDisabled();
  // 清單：lead 標 Supervisor
  await page.goto("/#/agents");
  const card = page.locator(".acard").filter({ has: page.getByRole("heading", { name: "lead", exact: true }) });
  await expect(card.locator(".tag", { hasText: "Supervisor" })).toHaveAttribute("title", "監督：main");
  // reviewer 的頁面：選 lead 當 Supervisor (main 被監督，不在選項)；同時監督別人時前端擋下
  await page.goto("/#/agents/reviewer");
  const rform = page.locator("main").getByRole("form", { name: "Agent 設定" });
  const rsup = rform.getByRole("region", { name: "監督" });
  const sors = rsup.getByRole("group", { name: "Supervisor" });
  await expect(sors.getByRole("checkbox")).toHaveCount(2);
  await expect(sors.getByLabel("main")).toHaveCount(0);
  await sors.getByLabel("lead").check();
  await rsup.getByRole("group", { name: "監督的 Agent" }).getByLabel("auto-1").check();
  await rform.getByRole("button", { name: "儲存 Agent 設定" }).click();
  await expect(rsup.getByRole("alert")).toContainText("只有兩層");
  await rsup.getByRole("group", { name: "監督的 Agent" }).getByLabel("auto-1").uncheck();
  await rform.getByRole("button", { name: "儲存 Agent 設定" }).click();
  const rconfirm = page.getByRole("dialog", { name: "新增監督" });
  await expect(rconfirm).toContainText("lead → reviewer");
  // 取消時不送出
  await rconfirm.getByRole("button", { name: "取消" }).click();
  await expect(rconfirm).toBeHidden();
  await rform.getByRole("button", { name: "儲存 Agent 設定" }).click();
  const rsave = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await rconfirm.getByRole("button", { name: "儲存" }).click();
  expect((await rsave).postDataJSON()).toMatchObject({ name: "reviewer", supervises: [], supervisors: ["lead"] });
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已儲存 Agent 設定" })).toBeVisible();
  await page.request.get("/__e2e/reset");
  await done();
});

test("Agent：指揮 (新增可指揮的 Agent 先確認；取消不送出，確認後儲存)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/agents/main");
  const group = page.getByRole("group", { name: "可指揮的 Agent" });
  await expect(group.getByLabel("main", { exact: true })).toHaveCount(0);
  await group.getByLabel("reviewer").check();
  await page.getByRole("button", { name: "儲存 Agent 設定" }).click();
  const confirm = page.getByRole("dialog", { name: "新增指揮" });
  await expect(confirm).toContainText("新增可指揮的 Agent：reviewer");
  await confirm.getByRole("button", { name: "取消" }).click();
  await expect(page.getByText("有未儲存的變更")).toBeVisible();
  const save = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await page.getByRole("button", { name: "儲存 Agent 設定" }).click();
  await page.getByRole("dialog", { name: "新增指揮" }).getByRole("button", { name: "儲存" }).click();
  expect((await save).postDataJSON()).toMatchObject({ name: "main", coordinates: ["reviewer"] });
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已儲存 Agent 設定" })).toBeVisible();
  // 移除不必確認
  await group.getByLabel("reviewer").uncheck();
  const save2 = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await page.getByRole("button", { name: "儲存 Agent 設定" }).click();
  expect((await save2).postDataJSON()).toMatchObject({ coordinates: [] });
  await done();
});

test("Agent：刪除 (確認說明保留 workspace；有 session、Auto 開啟、被指定任務時伺服器拒絕；成功後回到清單)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  const del = async () => {
    const name = (await page.locator("main h1").textContent()) ?? "";
    await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "刪除 Agent" }).click();
    const dlg = page.getByRole("dialog", { name: "刪除 Agent" });
    await expect(dlg.locator(".risk-facts dt")).toHaveText(["刪除", "保留", "無法刪除"]);
    await expect(dlg.locator(".risk-facts dd")).toHaveText(["設定與 Tool 權限", "workspace 的資料夾與其中的 CLAUDE.md", "有 session、Auto 開啟、持有或被指定任務時"]);
    // 要輸入名稱才能刪除
    await expect(dlg.getByRole("button", { name: "刪除" })).toBeDisabled();
    await dlg.getByLabel(/^輸入 .+ 確認$/).fill(name.toUpperCase());
    await expect(dlg.getByRole("button", { name: "刪除" })).toBeDisabled();
    await dlg.getByLabel(/^輸入 .+ 確認$/).fill(name);
    const req = page.waitForRequest((r) => r.url().endsWith("/api/agents/delete"));
    await dlg.getByRole("button", { name: "刪除" }).click();
    return (await req).postDataJSON();
  };
  // 取消不送出
  await page.goto("/#/agents/main");
  await expect(page.locator("main h1")).toHaveText("main");
  await page.request.get("/__e2e/requests?clear=1");
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "刪除 Agent" }).click();
  await page.getByRole("dialog", { name: "刪除 Agent" }).getByRole("button", { name: "取消" }).click();
  const sent = (await (await page.request.get("/__e2e/requests")).json()) as { path: string }[];
  expect(sent.filter((r) => r.path === "/api/agents/delete")).toEqual([]);
  // 有 session
  expect(await del()).toEqual({ name: "main" });
  await expect(page.locator("#toasts").getByRole("alert")).toContainText("agent main has 1 session(s)");
  await expect(page).toHaveURL(/#\/agents\/main$/);
  // Auto 開啟中
  await page.goto("/#/agents/auto-1");
  await expect(page.locator("main h1")).toHaveText("auto-1");
  await del();
  await expect(page.locator("#toasts").getByRole("alert")).toContainText("auto is on for agent auto-1");
  // 被指定任務 (指定 MR 給 reviewer)
  await page.goto("/#/tasks");
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "由 MR 或 Issue 建立" }).click();
  const mr = page.getByRole("dialog", { name: "由 MR 或 Issue 建立任務" });
  await mr.getByLabel("專案").fill("group/app");
  await mr.getByLabel("MR (iid)").fill("5");
  await page.getByRole("combobox", { name: "Agent", exact: true }).click();
  await page.getByRole("option", { name: "reviewer", exact: true }).click();
  await mr.getByRole("button", { name: "建立任務" }).click();
  await expect(mr).toBeHidden();
  await page.goto("/#/agents/reviewer");
  await expect(page.locator("main h1")).toHaveText("reviewer");
  await del();
  await expect(page.locator("#toasts").getByRole("alert")).toContainText(/task \d+ is assigned to agent reviewer/);
  // 成功：toast，回到清單，卡片消失
  await page.goto("/#/agents");
  await page.getByRole("button", { name: "新增 Agent" }).click();
  await page.getByRole("dialog", { name: "新增 Agent" }).getByLabel("名稱", { exact: true }).fill("tmp");
  await page.getByRole("dialog", { name: "新增 Agent" }).getByRole("button", { name: "新增" }).click();
  await expect(page).toHaveURL(/#\/agents\/tmp$/);
  expect(await del()).toEqual({ name: "tmp" });
  await expect(page).toHaveURL(/#\/agents$/);
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已刪除 tmp" })).toBeVisible();
  await expect(page.locator(".acard")).toHaveCount(4);
  await expect(page.locator("#toasts").getByRole("alert")).toHaveCount(0);
  await page.request.get("/__e2e/reset");
  await done();
});

test("Agent 與 Environment 改名、已移除的 Agent (不可進入)、轉送的說明在 ⓘ", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  // 已移除的 Agent：標示「已移除」，沒有詳細連結與 Auto 開關
  await page.goto("/#/agents");
  // 收在清單下方的「已移除」區
  const sec = page.locator("details.ag-removed-sec");
  await expect(sec.locator("summary")).toContainText("已移除 (有殘留的 session 或任務) 1");
  await sec.locator("summary").click();
  const old = sec.locator(".acard").filter({ has: page.getByRole("heading", { name: "old-bot", exact: true }) });
  await expect(old.locator(".tag.warn")).toHaveText("已移除");
  await expect(old.locator(".ag-open")).toHaveCount(0);
  await expect(old.locator(".ag-autorow")).toHaveCount(0);
  await expect(old.locator(".ag-removed")).toContainText("已從設定移除");
  await expect(old.locator(".ag-removed [data-tip*='釋放任務']")).toHaveCount(1);
  // 直接進入已移除的 Agent：不能開啟 Auto
  await page.goto("/#/agents/old-bot");
  await expect(page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "開啟 Auto" })).toBeDisabled();
  // 改名：格式不對在前端擋下；伺服器拒絕 (有 session) 顯示在對話框
  await page.goto("/#/agents/main");
  await expect(page.locator("main h1")).toHaveText("main");
  const open = async () => {
    await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "改名" }).click();
    return page.getByRole("dialog", { name: /改名$/ });
  };
  let dlg = await open();
  // 開啟時焦點在輸入欄位 (不是關閉鈕)
  await expect(dlg.getByLabel("新名稱", { exact: true })).toBeFocused();
  await expect(dlg.locator(".risk-facts dt")).toHaveText(["跟著改", "維持舊名", "無法改名"]);
  await dlg.getByLabel("新名稱", { exact: true }).fill("../x");
  await dlg.getByRole("button", { name: "改名" }).click();
  await expect(dlg.locator(".field-e")).toBeVisible();
  await dlg.getByLabel("新名稱", { exact: true }).fill("lead");
  await dlg.getByRole("button", { name: "改名" }).click();
  await expect(dlg.locator(".msgbar")).toContainText("main has 1 session(s)");
  await dlg.getByRole("button", { name: "取消" }).click();
  // 成功：切到新名稱的頁面
  await page.goto("/#/agents/reviewer");
  await expect(page.locator("main h1")).toHaveText("reviewer");
  dlg = await open();
  await dlg.getByLabel("新名稱", { exact: true }).fill("checker");
  await dlg.getByRole("button", { name: "改名" }).click();
  await expect(page).toHaveURL(/#\/agents\/checker$/);
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已把 reviewer 改名為 checker" })).toBeVisible();
  // Environment：default 沒有改名；web 改名後 Agent 跟著改
  await page.goto("/#/environments/default");
  await expect(page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "改名" })).toHaveCount(0);
  await page.goto("/#/environments/web");
  dlg = await open();
  await dlg.getByLabel("新名稱", { exact: true }).fill("front");
  await dlg.getByRole("button", { name: "改名" }).click();
  await expect(page).toHaveURL(/#\/environments\/front$/);
  await page.goto("/#/agents/checker");
  await expect(page.locator(".ag-meta")).toContainText("front");
  // 轉送的說明：頁面上沒有段落，在「轉送」旁的 ⓘ (focus 顯示)
  await page.goto("/#/environments");
  await expect(page.getByText("轉送把容器內 listen 的 port").first()).toBeHidden();
  const info = page.getByRole("button", { name: "轉送的說明" }).first();
  await info.focus();
  await expect(page.getByRole("tooltip").filter({ hasText: "轉送把容器內 listen 的 port" }).first()).toBeVisible();
  await page.request.get("/__e2e/reset");
  await done();
});

test("Auto 頁：各 Agent 的狀態與執行中的任務、分派順序、等待中、執行紀錄 (失敗標示)、開關紀錄", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.getByRole("navigation", { name: "主要" }).getByRole("link", { name: "Auto" }).click();
  await expect(page).toHaveURL(/#\/auto$/);
  await expect(page.locator("main h1")).toHaveText("Auto");
  const agents = page.getByRole("region", { name: "Agent 狀態" });
  const row = (name: string) => agents.locator("tbody tr").filter({ has: page.getByText(name, { exact: true }) });
  await expect(agents.locator("tbody tr")).toHaveCount(3);
  await expect(row("auto-1")).toContainText(/開啟 · 剩餘 (19|20) 分/);
  await expect(row("auto-1")).toContainText("#16");
  await expect(row("auto-1")).toContainText("<img src=x onerror=alert(1)>");
  // 剩餘 = 每個任務 15 分 − 已執行 8 分 30 秒
  await expect(row("auto-1").locator(".ag-left")).toHaveText("剩餘 6 分");
  await expect(row("main")).toContainText("關閉");
  // Auto 欄：開關與狀態在同一格；沒有最右側的操作欄
  await expect(agents.locator("thead th")).toHaveText(["Agent", "Environment", "Auto", "並行", "每個任務", "規則", "執行中"]);
  await expect(row("auto-1").locator("td").nth(2).getByRole("switch", { name: "auto-1 的 Auto" })).toHaveAttribute("aria-checked", "true");
  await expect(row("main").locator("td").nth(2).getByRole("switch", { name: "main 的 Auto" })).toHaveAttribute("aria-checked", "false");
  await expect(agents.getByRole("button", { name: /的 Auto$/ })).toHaveCount(0);
  // 分派順序：移動後立即儲存 (沒有儲存按鈕)；儲存中停用移動
  const order = page.getByRole("region", { name: "分派順序" });
  await expect(order.locator("li .ato-name")).toHaveText(["auto-1", "reviewer", "main"]);
  await expect(order).toContainText("不會改交給下一個 Agent");
  await expect(order.getByRole("button", { name: /儲存|復原/ })).toHaveCount(0);
  await expect(order.getByRole("button", { name: "auto-1 上移" })).toBeDisabled();
  await page.request.get(`/__e2e/delay?method=POST&path=${encodeURIComponent("/api/auto/order")}&ms=600`);
  const save = page.waitForRequest((r) => r.url().endsWith("/api/auto/order"));
  await order.getByRole("button", { name: "auto-1 下移" }).click();
  await expect(order.locator("li .ato-name")).toHaveText(["reviewer", "auto-1", "main"]);
  await expect(order.getByRole("status", { name: "儲存中" })).toBeVisible();
  await expect(order.getByRole("button", { name: "main 上移" })).toBeDisabled();
  expect((await save).postDataJSON()).toEqual({ agents: ["reviewer", "auto-1", "main"] });
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已更新分派順序" })).toBeVisible();
  await expect(order.getByRole("button", { name: "main 上移" })).toBeEnabled();
  await page.request.get("/__e2e/delay?clear=1");
  expect(((await (await page.request.get("/__e2e/lists")).json()) as { auto: { order: string[] } }).auto.order).toEqual(["reviewer", "auto-1", "main"]);
  // 儲存失敗：顯示錯誤，回到伺服器的順序
  await page.request.get("/__e2e/auto?failOrder=1");
  await order.getByRole("button", { name: "main 上移" }).click();
  await expect(page.locator("#toasts").getByRole("alert")).toContainText("auto order could not be saved");
  await expect(order.locator("li .ato-name")).toHaveText(["reviewer", "auto-1", "main"]);
  await page.request.get("/__e2e/auto?failOrder=0");
  // 等待中
  const waiting = page.getByRole("region", { name: "等待中" });
  await expect(waiting.locator("tbody tr")).toHaveCount(2);
  await expect(waiting.locator("tbody tr").first()).toContainText("auto-1 is busy");
  await expect(waiting.locator("tbody tr").nth(1).locator("td").nth(1)).toHaveText("—");
  // 執行紀錄：本地時間、時間長度、失敗的列標示
  const history = page.getByRole("region", { name: "執行紀錄" });
  await expect(history.locator("tbody tr")).toHaveCount(3);
  await expect(history.locator("tbody tr").first().locator("td").nth(3)).toHaveText("執行中");
  const failed = history.locator("tbody tr").filter({ hasText: "timeout" });
  await expect(failed).toHaveClass(/ato-failed/);
  await expect(failed.locator(".bad-t")).toBeVisible();
  // 24 小時內為相對時間，完整時間在 title
  await expect(failed.locator("td").nth(2)).toHaveText(/^(剛剛|\d+ (分|小時)前)$/);
  await expect(failed.locator("td").nth(2).locator("[title]")).toHaveAttribute("title", /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/);
  await expect(failed.locator("td").nth(4)).toHaveText("15 分");
  await expect(history.locator("tbody tr").filter({ hasText: "完成：LGTM" })).not.toHaveClass(/ato-failed/);
  // 開關紀錄
  const toggles = page.getByRole("region", { name: "開關紀錄" });
  await expect(toggles.locator("tbody tr").first()).toContainText("開啟");
  await expect(toggles.locator("tbody tr").first()).toContainText("CLI");
  await expect(toggles.locator("tbody tr").nth(1)).toContainText("WebUI");
  // 開啟 main 的 Auto：開關紀錄多一筆 (WebUI)
  await row("main").getByRole("switch", { name: "main 的 Auto" }).click();
  await page.getByRole("dialog", { name: "開啟 main 的 Auto" }).getByRole("button", { name: "確認開啟" }).click();
  await expect(row("main")).toContainText(/開啟 · 剩餘/);
  await expect(row("main").getByRole("switch", { name: "main 的 Auto" })).toHaveAttribute("aria-checked", "true");
  await expect(toggles.locator("tbody tr").first()).toContainText("main");
  await expect(toggles.locator("tbody tr").first()).toContainText("WebUI");
  // GitLab 未就緒：頁面不另外提示 (開啟的確認才提醒)
  await page.request.get("/__e2e/auto?ready=0");
  await page.getByRole("button", { name: "重新整理" }).click();
  await expect(page.getByText(/不會交給 Auto/)).toHaveCount(0);
  // 開啟的確認：GitLab 未就緒是另外的提醒 (不在警示框內)
  await row("reviewer").getByRole("switch", { name: "reviewer 的 Auto" }).click();
  const startDlg = page.getByRole("dialog", { name: "開啟 reviewer 的 Auto" });
  await expect(startDlg.locator(".risk-note")).toHaveText("GitLab 尚未就緒：MR、Issue 不會交給 Auto，只處理一般任務。");
  await expect(startDlg.locator(".lz-warn")).not.toContainText("GitLab");
  await startDlg.getByRole("button", { name: "取消" }).click();
  // 停止：開關關閉後立即停止
  const stop = page.waitForRequest((r) => r.url().endsWith("/api/auto/stop"));
  await row("main").getByRole("switch", { name: "main 的 Auto" }).click();
  expect((await stop).postDataJSON()).toEqual({ agent: "main" });
  await expect(row("main").getByRole("switch", { name: "main 的 Auto" })).toHaveAttribute("aria-checked", "false");
  await page.request.get("/__e2e/auto?ready=1");
  await page.request.get("/__e2e/reset");
  await done();
});

test("稽核：內層選單、摘要、主機的篩選、Tool 的 agent 篩選、網站與套件一鍵允許 (確認後才送出)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/audit");
  const sub = page.getByRole("navigation", { name: "稽核" });
  await expect(page.locator("main h1")).toHaveText("稽核紀錄");
  await expect(sub.getByRole("link")).toHaveText(["摘要", "主機", "任務事件", "Tool", "拒絕的操作", "網站", "套件", "Auto log", "Daemon log"]);
  await expect(page.locator(".au-card").first()).toContainText("412");
  await expect(page.locator("main")).not.toContainText("Prompt");

  await sub.getByRole("link", { name: "主機" }).click();
  const range = page.locator(".foot-range");
  await expect(range).toHaveText("1 - 50 / 250");
  const req = page.waitForRequest((r) => /\/api\/audit\/host\?days=7&q=&category=logins&origin=all&event=&page=1&size=50$/.test(r.url()));
  await page.getByRole("combobox", { name: "類別", exact: true }).click();
  await page.getByRole("option", { name: "登入", exact: true }).click();
  await req;
  // 事件以中文顯示，原本的事件名稱在 title
  await expect(page.locator("table.grid tbody tr:not(.au-day)").first().locator('[title="web_login"]')).toBeVisible();
  // 來源欄
  await expect(page.locator("table.grid thead th").nth(1)).toHaveText("來源");
  await expect(page.locator("table.grid tbody tr:not(.au-day)").first().locator("td").nth(1)).toHaveText("WebUI");
  // 事件是有搜尋 icon 的輸入框 (不是下拉)；格式錯誤不送出
  await expect(page.getByRole("combobox", { name: "事件" })).toHaveCount(0);
  await page.getByLabel("事件").fill("Web Login");
  await page.getByLabel("事件").press("Enter");
  await expect(page.locator("#toasts").getByRole("alert")).toContainText("只能用 a-z 與 _");
  // 失焦時送出
  await page.getByLabel("事件").fill("web_logout");
  const byEvent = page.waitForRequest((r) => /\/api\/audit\/host\?.*&event=web_logout&/.test(r.url()));
  await page.getByLabel("事件").blur();
  await byEvent;
  await expect(page.locator("table.grid tbody tr:not(.au-day)")).toHaveCount(1);

  await sub.getByRole("link", { name: "Tool" }).click();
  await expect(range).toHaveText("1 - 45 / 45");
  await expect(page.locator("table.grid tbody tr:not(.au-day)").first()).toContainText("<img src=x onerror=alert(1)>");
  // Agent 篩選是下拉 (agent 清單)
  await page.getByRole("combobox", { name: "Agent", exact: true }).click();
  await expect(page.getByRole("listbox").getByRole("option")).toHaveText(["全部", "main", "auto-1", "reviewer", "old-bot"]);
  await page.getByRole("option", { name: "main" }).click();
  await expect(range).toHaveText("1 - 22 / 22");
  // 失敗有圖示 (不只靠顏色)
  await expect(page.locator("table.grid tbody tr:not(.au-day)").filter({ hasText: "失敗" }).first().locator(".bad-t svg")).toHaveCount(1);

  // 網站：封鎖的列可一鍵允許 (去掉 port)，取消時不送出
  await sub.getByRole("link", { name: "網站" }).click();
  await expect(page.getByRole("combobox", { name: "Agent", exact: true })).toHaveCount(0);
  // 允許欄有表頭 (螢幕閱讀器)
  await expect(page.locator("table.grid thead th").last()).toHaveText("操作");
  // port 造成的封鎖：沒有允許
  await expect(page.locator("table.grid tbody tr:not(.au-day)").filter({ hasText: "blocked3.example.com:22" }).getByRole("button")).toHaveCount(0);
  const blocked = page.locator("table.grid tbody tr:not(.au-day)").filter({ hasText: "blocked0.example.com:443" }).first();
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
  await expect(page.locator("table.grid tbody tr:not(.au-day)").filter({ hasText: "blocked0.example.com:443" }).locator("td.au-act")).toHaveText(["已允許", "已允許"]);
  // 放行的列沒有按鈕
  await expect(page.locator("table.grid tbody tr:not(.au-day)").filter({ hasText: "api.anthropic.com:443" }).first().getByRole("button")).toHaveCount(0);

  await sub.getByRole("link", { name: "套件" }).click();
  // 版本欄只有版本；原因為中文；白名單以外的拒絕原因沒有允許
  await expect(page.locator("table.grid tbody tr:not(.au-day)").first().locator("td").nth(3)).toHaveText("1.3.0");
  await expect(page.locator("table.grid tbody tr:not(.au-day)").first()).toContainText("拒絕：不在白名單");
  await expect(page.locator("table.grid tbody tr:not(.au-day)").filter({ hasText: "拒絕：無法辨識的請求" }).getByRole("button")).toHaveCount(0);
  const denied = page.locator("table.grid tbody tr:not(.au-day)").filter({ has: page.getByRole("cell", { name: "left-pad-4", exact: true }) });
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

test("任務詳情：事件時間軸、MR 與 Repo 的連結 (新分頁、noopener)、跳到稽核並帶入篩選", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/tasks");
  await page.getByRole("link", { name: "MR !34 review: 修正登入流程" }).click();
  // 選取的任務在網址
  await expect(page).toHaveURL(/#\/tasks\?id=12$/);
  const blade = page.getByRole("complementary", { name: "詳細" });
  await expect(blade.locator(".tk-tl li")).toHaveCount(2);
  await expect(blade.locator(".tk-tl li").nth(1)).toContainText("claimed");
  const gl = blade.getByRole("link", { name: "MR !34" });
  await expect(gl).toHaveAttribute("href", "https://gitlab.example.com/group/app/-/merge_requests/34");
  await expect(gl).toHaveAttribute("target", "_blank");
  await expect(gl).toHaveAttribute("rel", "noopener noreferrer");
  await expect(blade.getByRole("link", { name: "Repo" })).toHaveAttribute("href", "https://gitlab.example.com/group/app");
  await blade.getByRole("link", { name: "稽核" }).click();
  await expect(page).toHaveURL(/#\/audit\/tasks\?q=task%3D12%20$/);
  await expect(page.getByLabel("關鍵字")).toHaveValue("task=12 ");
  // 使用者建立的任務沒有 GitLab 連結
  await page.goBack();
  await expect(page).toHaveURL(/#\/tasks\?id=12$/);
  await expect(page.getByRole("complementary", { name: "詳細" }).getByRole("heading", { level: 2 })).toHaveText("MR !34 review: 修正登入流程");
  await page.getByRole("link", { name: "整理 roadmap" }).click();
  await expect(page).toHaveURL(/#\/tasks\?id=18$/);
  await expect(page.getByRole("complementary", { name: "詳細" }).locator(".tk-link[target=_blank]")).toHaveCount(0);
  // 關閉：網址回到清單；直接開網址 (不在「未結束」範圍的任務) 也會開面板
  await page.getByRole("complementary", { name: "詳細" }).getByRole("button", { name: "關閉" }).click();
  await expect(page).toHaveURL(/#\/tasks$/);
  await expect(page.getByRole("complementary", { name: "詳細" })).toHaveCount(0);
  await page.goto("/#/tasks?id=9");
  await expect(page.getByRole("complementary", { name: "詳細" }).getByRole("heading", { level: 2 })).toHaveText("已完成的任務");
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
  await card.locator(".frow", { hasText: "傳送使用統計" }).getByRole("button", { name: "說明" }).hover();
  await expect(tip).toBeVisible();
  await expect(tip).toContainText("預設關閉");
  await page.mouse.move(0, 0);
  await expect(tip).toBeHidden();
  await card.locator(".frow", { hasText: "傳送使用統計" }).getByRole("button", { name: "說明" }).focus();
  await expect(tip).toBeVisible();
  // 每一列都有說明
  await page.goto("/#/settings/gitlab");
  // 第一次載入的骨架消失後才數
  await expect(page.locator(".frow-skel")).toHaveCount(0);
  await expect(page.locator(".frow").first()).toBeVisible();
  expect(await page.locator(".frow").count()).toBe(await page.locator(".frow .set-info").count());

  await page.goto("/#/settings/packages");
  const learn = page.getByRole("region", { name: "學習模式" });
  await expect(learn).toContainText("已結束，待勾選");
  // 在篩選列之上，與 auto 同一種狀態列
  expect(await learn.evaluate((e) => !!(e.compareDocumentPosition(document.querySelector(".filters")!) & Node.DOCUMENT_POSITION_FOLLOWING))).toBe(true);
  await expect(learn.locator(".stbar")).toHaveCount(1);
  // 操作在工具列 (關閉時「開始學習」、進行中「結束學習」、待勾選「檢視學到的套件」)
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "檢視學到的套件" }).click();
  const review = learn.getByRole("group", { name: "學到的套件" });
  const table = review.locator("table");
  await expect(table.locator("thead th")).toHaveText(["", "生態系", "套件", "版本", "次數", "第一次 / 最後一次", "來源", "風險"]);
  await expect(table.locator("tbody tr")).toHaveCount(6);
  await expect(review).toContainText("已選 0 / 共 6");
  await expect(review).toContainText("依賴關係分組尚未提供：Portia 只看得到請求，無法得知套件之間的依賴。");
  await expect(review).toContainText("「全選」不會勾選疑似 typosquat 的套件");
  // 一列：生態系顯示名稱、版本以逗號列出 (截斷，完整內容在 title)、次數、本地時間、來源
  const types = table.locator("tbody tr").filter({ hasText: "@types/react" });
  await expect(types.locator("td").nth(1)).toHaveText("npm");
  await expect(types.locator("td").nth(3)).toHaveAttribute("title", /^19\.0\.0, 19\.0\.1, .*, 19\.1\.1$/);
  await expect(types.locator("td").nth(4)).toHaveText("40");
  await expect(types.locator("td").nth(5)).toHaveText(/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2} \/ \d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/);
  await expect(types.locator("td").nth(6)).toHaveText("main, web");
  await expect(table.locator("tbody tr").filter({ hasText: "Newtonsoft.Json" }).locator("td").nth(1)).toHaveText("NuGet");
  await expect(table.locator("tbody tr").filter({ hasText: "requests-oauthlib" }).locator("td").nth(5)).toHaveText("— / —");
  // 風險：疑似 typosquat 的 chip
  await expect(table.locator("tbody tr").filter({ hasText: "lodahs" }).locator(".chip.warn")).toHaveText("疑似 typosquat：像 lodash");
  await expect(table.locator(".chip.warn")).toHaveCount(2);
  await expect(table.locator("tbody tr").filter({ hasText: "loose-envify" }).locator("td").nth(7)).toHaveText("");
  // 不可信的文字以純文字顯示 (HTML 不解析、bidi 換成 �)
  const bad = table.locator("tbody tr").filter({ hasText: "reqeusts" });
  await expect(bad.locator("td").nth(3)).toHaveText("2.32.0<img src=x onerror=alert(1)>");
  await expect(bad.locator("td").nth(6)).toHaveText("<b>evil</b>\uFFFD");
  expect(await table.locator("img, b").count()).toBe(0);
  expect(await learn.locator("[style]").count()).toBe(0);
  // 沒勾選時「加入白名單」停用；「全部捨棄」是次要按鈕，要確認，取消時不送出
  await expect(learn.getByRole("button", { name: "加入白名單 (0)" })).toBeDisabled();
  await expect(learn.getByRole("button", { name: "全部捨棄" })).not.toHaveClass(/pri/);
  await learn.getByRole("button", { name: "全部捨棄" }).click();
  const discard = page.getByRole("dialog", { name: "全部捨棄" });
  await expect(discard).toContainText("無法復原");
  await discard.getByRole("button", { name: "取消" }).click();
  expect((await (await page.request.get("/__e2e/lists")).json()).learnApplied).toEqual([]);
  // 全選：略過疑似 typosquat (lodahs、reqeusts)，表頭為 checked
  const all = review.getByRole("checkbox", { name: "全選" });
  await all.check();
  await expect(review).toContainText("已選 4 / 共 6");
  await expect(review.getByRole("checkbox", { name: "選取 lodahs" })).not.toBeChecked();
  await expect(review.getByRole("checkbox", { name: "選取 reqeusts" })).not.toBeChecked();
  await expect(review.getByRole("checkbox", { name: "選取 loose-envify" })).toBeChecked();
  await expect(all).toBeChecked();
  // 再按一次全部取消
  await all.click();
  await expect(review).toContainText("已選 0 / 共 6");
  await expect(all).not.toBeChecked();
  // 部分勾選：表頭為 indeterminate
  await review.getByRole("checkbox", { name: "選取 loose-envify" }).check();
  await expect(all).toBeChecked({ indeterminate: true });
  expect(await all.evaluate((e) => (e as HTMLInputElement).indeterminate)).toBe(true);
  // 生態系篩選：只顯示 PyPI；全選只勾畫面上的非 typosquat 列，畫面外的勾選保留
  await review.getByRole("combobox", { name: "生態系" }).click();
  await page.getByRole("option", { name: "PyPI" }).click();
  await expect(table.locator("tbody tr")).toHaveCount(2);
  await expect(table.locator("tbody")).not.toContainText("loose-envify");
  await expect(all).not.toBeChecked({ indeterminate: true });
  await all.check();
  await expect(review).toContainText("已選 2 / 共 6 (上限 500) (1 個不在篩選結果中)");
  await expect(review.getByRole("checkbox", { name: "選取 reqeusts" })).not.toBeChecked();
  // typosquat 需逐一勾選
  await review.getByRole("checkbox", { name: "選取 reqeusts" }).check();
  await expect(review).toContainText("已選 3 / 共 6");
  await review.getByRole("checkbox", { name: "選取 reqeusts" }).uncheck();
  // 名稱搜尋 (不分大小寫)
  await review.getByRole("combobox", { name: "生態系" }).click();
  await page.getByRole("option", { name: "全部" }).click();
  await review.getByRole("searchbox", { name: "篩選套件名稱" }).fill("NEWTON");
  await expect(table.locator("tbody tr")).toHaveCount(1);
  await expect(table.locator("tbody tr")).toContainText("Newtonsoft.Json");
  await review.getByRole("searchbox", { name: "篩選套件名稱" }).fill("zzz");
  await expect(table.locator("tbody tr")).toHaveText("沒有符合篩選的套件");
  await expect(all).toBeDisabled();
  await review.getByRole("searchbox", { name: "篩選套件名稱" }).fill("");
  await review.getByRole("checkbox", { name: "選取 lodahs" }).check();
  // 只送出勾選的套件 (生態系與名稱，依清單順序)；成功訊息
  const apply = page.waitForRequest((r) => r.url().endsWith("/api/learn/apply"));
  await learn.getByRole("button", { name: "加入白名單 (3)" }).click();
  expect((await apply).postDataJSON()).toEqual({
    packages: [
      { ecosystem: "npm", name: "loose-envify" },
      { ecosystem: "npm", name: "lodahs" },
      { ecosystem: "pypi", name: "requests-oauthlib" },
    ],
  });
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已加入 3 個套件到白名單" })).toBeVisible();
  // 關閉時不顯示狀態列
  await expect(learn.locator(".stbar")).toHaveCount(0);
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "開始學習" }).click();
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
  await expect(page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "結束學習" })).toBeVisible();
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
  test.setTimeout(300_000);
  const pages: [string, string, ((p: Page) => Promise<void>) | null][] = [
    ["overview", "#/", null],
    ["system", "#/system", null],
    ["system-log", "#/system", async (p) => p.getByRole("button", { name: "egress", exact: true }).click()],
    ["agents", "#/agents", null],
    ["agents-todo", "#/agents/main", async (p) => p.getByRole("region", { name: "待辦" }).scrollIntoViewIfNeeded()],
    ["settings-gitlab", "#/settings/gitlab", async (p) => p.locator(".frow", { hasText: "相關 MR 上限" }).scrollIntoViewIfNeeded()],
    ["agents-cmd", "#/agents/main", async (p) => {
      await p.getByRole("region", { name: "程序" }).locator("tbody tr").first().getByRole("button").click();
    }],
    ["agents-auto-start", "#/agents", async (p) => p.getByRole("button", { name: "開啟 reviewer 的 Auto" }).click()],
    ["agents-edit", "#/agents/reviewer", null],
    ["auto", "#/auto", null],
    ["approvals", "#/approvals", null],
    ["environments", "#/environments", null],
    ["environment-permanent-forward", "#/environments", async (p) => {
      await p.getByRole("button", { name: "轉送 default 的 5173", exact: true }).click();
      await p.getByRole("menuitem", { name: "永久轉送 default 的 5173" }).click();
    }],
    ["environment-edit", "#/environments/web", null],
    ["audit-auto-log", "#/audit/auto", null],
    ["settings-claude", "#/settings/claude", null],
    ["settings-mirror", "#/settings/mirror", null],
    ["audit-summary", "#/audit/summary", null],
    ["audit-host", "#/audit/host", null],
    ["audit-tools", "#/audit/tools", null],
    ["audit-hosts", "#/audit/hosts", null],
    ["audit-packages", "#/audit/packages", null],
    ["task-detail", "#/tasks?id=12", null],
    ["settings-info", "#/settings/agent", async (p) => p.getByRole("region", { name: "Claude Code" }).getByRole("button", { name: "說明" }).hover()],
    ["settings-learn", "#/settings/packages", null],
    ["settings-learn-review", "#/settings/packages", async (p) => {
      await p.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "檢視學到的套件" }).click();
      await p.getByRole("region", { name: "學習模式" }).getByRole("checkbox").first().check();
    }],
    ["settings-learn-discard", "#/settings/packages", async (p) => {
      await p.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "檢視學到的套件" }).click();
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
        await settle(page);
        if (act) await act(page);
        await page.waitForTimeout(300);
        await page.screenshot({ path: `${env.URAN_SHOTS}/${name}-${scheme}.png` });
      }
    });
  }
});
