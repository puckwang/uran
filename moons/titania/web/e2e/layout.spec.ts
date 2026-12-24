// 導覽、稽核紀錄的 log、核准的轉送風險、右側面板的寬度 (預設、拖曳、鍵盤、保存)、對話框的固定標題與按鈕。
// 假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Page } from "@playwright/test";
import { settle, track } from "./settle";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

/** CSP 違規、頁面錯誤、alert、style 屬性 (整份文件)；測試刻意觸發的 4xx 以外不可有 console 錯誤 */
async function guard(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if ((m.type() === "error" || m.type() === "warning") && !/status of 40[019]/.test(m.text())) errors.push(m.text());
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
    expect(await page.locator("[style]").count()).toBe(0);
  };
}

test.beforeEach(({ page }) => track(page));

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/approvals?reset=1");
  await request.get("/__e2e/reset");
});

test("頂列的狀態：寬螢幕五個連結 (待核准醒目)，窄螢幕併成一顆按鈕，點了展開選單", async ({ page }) => {
  const done = await guard(page);
  await page.setViewportSize({ width: 1400, height: 800 });
  await login(page);
  const banner = page.getByRole("banner");
  const links = banner.getByRole("list", { name: "狀態" }).getByRole("link");
  await expect(links).toHaveCount(5);
  await expect(links.nth(2)).toHaveClass(/\bhot\b/);
  await expect(links.nth(0)).not.toHaveClass(/\bhot\b/);
  // 深色主題也用同一組頂列顏色
  await page.emulateMedia({ colorScheme: "dark" });
  await expect(links.nth(2)).toHaveCSS("color", "rgb(255, 214, 102)");
  await links.nth(3).click();
  await expect(page).toHaveURL(/#\/tasks\?status=all$/);
  await page.setViewportSize({ width: 600, height: 800 });
  await expect(banner.getByRole("list", { name: "狀態" })).toHaveCount(0);
  const btn = banner.getByRole("button", { name: /^狀態：處理中 \d+，待核准 \d+$/ });
  await expect(btn).toBeVisible();
  await btn.click();
  const menu = page.getByRole("menu", { name: /^狀態：/ });
  await expect(menu.getByRole("menuitem")).toHaveCount(5);
  await expect(menu.getByRole("menuitem").first()).toBeFocused();
  await menu.getByRole("menuitem", { name: /^待核准/ }).click();
  await expect(page).toHaveURL(/#\/approvals$/);
  await done();
});

test("導覽：上面為總覽、全部對話、任務、流程、排程、GitLab，下面為對話清單；新增對話、狀態、配額在頁首，設定、系統、稽核紀錄在使用者選單", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  const nav = page.getByRole("navigation", { name: "主要" });
  await expect(nav.locator(":scope > a")).toHaveText(["總覽", "新增對話", "全部對話", "任務", "流程", "排程", "GitLab"]);
  await expect(nav.locator(".navc-t")).toHaveText("對話");
  // 左側不顯示等待的提示 (改在對話列以點標示)
  await expect(nav.getByText(/格詢問|等你/)).toHaveCount(0);
  await expect(nav.getByRole("link", { name: "Agent" })).toHaveCount(0);
  await expect(nav.getByRole("link", { name: "設定" })).toHaveCount(0);
  // 新增對話在左側導覽 (全部對話上方)；頁首：狀態 (待核准取代原本的核准按鈕)、配額 (兩個圓餅，各自一顆按鈕)、通知、主題、使用者選單
  await expect(nav.getByRole("link", { name: "新增對話" })).toHaveAttribute("href", "#/chats/new");
  const banner = page.getByRole("banner");
  await expect(banner.getByRole("link", { name: "新增對話" })).toHaveCount(0);
  await expect(banner.locator(".hdr-quota .donut")).toHaveCount(2);
  await expect(banner.locator(".hdr-quota.hdr-btn")).toHaveCount(2);
  await expect(banner.getByRole("link", { name: /^待核准/ })).toHaveAttribute("href", "#/approvals");
  // 狀態在配額之前
  const st = (await banner.getByRole("list", { name: "狀態" }).boundingBox())!;
  expect(st.x + st.width).toBeLessThanOrEqual((await banner.locator(".hdr-quota").first().boundingBox())!.x);
  await page.getByRole("button", { name: "使用者選單" }).click();
  await expect(page.getByRole("menu", { name: "使用者選單" }).getByRole("menuitem")).toHaveText(["稽核紀錄", "用量分析", "系統", "設定", "登出"]);
  await page.keyboard.press("Escape");
  // 整頁不捲動 (只有內容區捲動)：導覽撐滿視窗；絕對定位的內容 (.sr-only 等) 不撐高整頁
  await expect(page.getByRole("region", { name: "Logs" })).toBeVisible();
  const doc = await page.evaluate(() => ({ sh: document.scrollingElement!.scrollHeight, ch: innerHeight, nav: document.querySelector(".nav")!.getBoundingClientRect().bottom }));
  expect(doc.sh).toBe(doc.ch);
  expect(doc.nav).toBe(doc.ch);
  // 詳細頁 (整頁)：所屬的導覽項目為目前頁；Agent 與 Environment 在設定裡 (導覽沒有目前頁)
  await page.goto("/#/agents/main");
  await expect(nav.locator("[aria-current=page]")).toHaveCount(0);
  await page.goto("/#/tasks?id=12");
  await expect(nav.getByRole("link", { name: "任務" })).toHaveAttribute("aria-current", "page");
  await page.goto("/#/chats/new");
  await expect(nav.getByRole("link", { name: "新增對話" })).toHaveAttribute("aria-current", "page");
  await page.goto("/#/chats");
  await expect(nav.getByRole("link", { name: "全部對話" })).toHaveAttribute("aria-current", "page");
  await done();
});

test("稽核紀錄：任務執行 log、Daemon log 分頁 (行數、重新整理、新的在上)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/audit");
  const sub = page.getByRole("navigation", { name: "稽核" });
  const first = page.waitForRequest((r) => /\/api\/logs\?service=tasks&lines=100$/.test(r.url()));
  await sub.getByRole("link", { name: "任務執行 log" }).click();
  await first;
  await expect(page).toHaveURL(/#\/audit\/runs$/);
  const region = page.getByRole("region", { name: "任務執行 log" });
  const rows = region.locator("table.sys-log tbody tr");
  await expect(rows.first()).toContainText("tasks line 40");
  await expect(rows.first().locator("td").nth(1)).toHaveText("tasks-1");
  const more = page.waitForRequest((r) => /\/api\/logs\?service=tasks&lines=500$/.test(r.url()));
  await region.getByRole("combobox", { name: "行數" }).click();
  await page.getByRole("option", { name: "500 行" }).click();
  await more;
  const again = page.waitForRequest((r) => /\/api\/logs\?service=tasks&lines=500$/.test(r.url()));
  await region.getByRole("button", { name: "重新整理" }).click();
  await again;
  // 表格在自己的區域內捲動 (頁面不捲動)
  expect(await page.evaluate(() => document.scrollingElement?.scrollTop ?? 0)).toBe(0);
  await sub.getByRole("link", { name: "Daemon log" }).click();
  await expect(page).toHaveURL(/#\/audit\/daemon$/);
  await expect(page.getByRole("region", { name: "Daemon log" }).locator("table.sys-log tbody tr").first()).toContainText("daemon line 40");
  await done();
});

test("核准：agent 以 request_forward 要求的永久轉送為高風險", async ({ page }) => {
  const done = await guard(page);
  await page.request.get("/__e2e/approvals?reset=1&forward=1");
  await login(page);
  await page.goto("/#/approvals");
  const card = page.locator("article.ap-card").filter({ has: page.getByRole("heading", { name: "轉送申請", exact: true }) });
  await expect(card).toHaveClass(/ap-high/);
  await expect(card.locator(".ap-risk")).toHaveText("高風險");
  await expect(card.getByRole("button", { name: "說明" })).toHaveAttribute("data-tip", /這個 port 會一直開著/);
  await done();
});

/** 面板與整個版面的寬度 */
async function widths(page: Page) {
  return page.evaluate(() => {
    const b = document.querySelector(".blade")!.getBoundingClientRect();
    const g = document.querySelector(".has-blade")!.getBoundingClientRect();
    return { blade: Math.round(b.width), total: Math.round(g.width), left: Math.round(b.left) };
  });
}

test("右側面板：預設 55%、拖曳與鍵盤調整 (限制在 420px 與 75%、清單至少 360px)、雙擊回預設、重新整理後保留；網址反映選取", async ({ page }) => {
  const done = await guard(page);
  await page.setViewportSize({ width: 1440, height: 900 });
  await login(page);
  await page.evaluate(() => localStorage.removeItem("uran.bladeWidth"));
  await page.goto("/#/tasks");
  await page.getByRole("link", { name: "MR !34 review: 修正登入流程" }).click();
  await expect(page).toHaveURL(/#\/tasks\?id=12$/);
  const blade = page.getByRole("complementary", { name: "詳細" });
  await expect(blade).toBeVisible();
  let w = await widths(page);
  // 1440 - 248 (導覽) = 1192；55% = 655.6
  expect(w.total).toBe(1192);
  expect(Math.abs(w.blade - 656)).toBeLessThanOrEqual(1);
  const grip = blade.getByRole("separator", { name: "調整面板寬度" });
  await expect(grip).toHaveAttribute("aria-orientation", "vertical");
  await expect(grip).toHaveAttribute("aria-valuemin", "420");
  // 最大：min(75% = 894, 1192 - 360 = 832) = 832
  await expect(grip).toHaveAttribute("aria-valuemax", "832");
  await expect(grip).toHaveAttribute("aria-valuenow", String(w.blade));

  // 鍵盤：左鍵加寬 32px、右鍵縮窄、End 最大、Home 最小
  await grip.focus();
  await page.keyboard.press("ArrowLeft");
  await expect.poll(async () => (await widths(page)).blade).toBe(w.blade + 32);
  await expect(grip).toHaveAttribute("aria-valuenow", String(w.blade + 32));
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowRight");
  await expect.poll(async () => (await widths(page)).blade).toBe(w.blade - 32);
  await page.keyboard.press("End");
  await expect.poll(async () => (await widths(page)).blade).toBe(832);
  await page.keyboard.press("Home");
  await expect.poll(async () => (await widths(page)).blade).toBe(420);
  expect(await page.evaluate(() => localStorage.getItem("uran.bladeWidth"))).toBe("420");

  // 拖曳：把手拖到 x = 700 → 寬度 = 1440 - 700 = 740
  let box = (await grip.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + 200);
  await page.mouse.down();
  await page.mouse.move(900, box.y + 200, { steps: 4 });
  await page.mouse.move(700, box.y + 200, { steps: 4 });
  await page.mouse.up();
  await expect.poll(async () => (await widths(page)).blade).toBe(740);
  expect(await page.evaluate(() => localStorage.getItem("uran.bladeWidth"))).toBe("740");
  // 拖過頭：限制在最大值 (清單至少 360px)
  box = (await grip.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + 200);
  await page.mouse.down();
  await page.mouse.move(250, box.y + 200, { steps: 4 });
  await page.mouse.up();
  await expect.poll(async () => (await widths(page)).blade).toBe(832);
  w = await widths(page);
  expect(w.left - 248).toBeGreaterThanOrEqual(360);

  // 重新整理後保留 (網址直接開面板)
  await page.reload();
  await expect(blade).toBeVisible();
  await expect.poll(async () => (await widths(page)).blade).toBe(832);
  // 存的值被竄改：不合格時用預設值
  await page.evaluate(() => localStorage.setItem("uran.bladeWidth", "99999px"));
  await page.reload();
  await expect(blade).toBeVisible();
  await expect.poll(async () => (await widths(page)).blade).toBe(656);
  // 雙擊回到預設
  await grip.focus();
  await page.keyboard.press("Home");
  await expect.poll(async () => (await widths(page)).blade).toBe(420);
  await grip.dblclick();
  await expect.poll(async () => (await widths(page)).blade).toBe(656);
  expect(await page.evaluate(() => localStorage.getItem("uran.bladeWidth"))).toBe("");

  // 系統的 log 面板共用同一個寬度
  await page.goto("/#/system");
  await page.locator("table.sys-grid").getByRole("button", { name: "egress", exact: true }).click();
  await expect(blade).toContainText("Log · egress");
  await expect.poll(async () => (await widths(page)).blade).toBe(656);

  // 上一頁、下一頁：網址的選取
  await page.goto("/#/tasks?id=12");
  await page.getByRole("link", { name: "整理 roadmap" }).click();
  await expect(blade.getByRole("heading", { level: 2 })).toHaveText("整理 roadmap");
  await page.goBack();
  await expect(blade.getByRole("heading", { level: 2 })).toHaveText("MR !34 review: 修正登入流程");
  await page.goForward();
  await expect(blade.getByRole("heading", { level: 2 })).toHaveText("整理 roadmap");
  await done();
});

test("窄螢幕 (< 960px)：面板在清單下方，沒有拖曳把手", async ({ page }) => {
  const done = await guard(page);
  await page.setViewportSize({ width: 900, height: 800 });
  await login(page);
  await page.goto("/#/tasks?id=12");
  const blade = page.getByRole("complementary", { name: "詳細" });
  await expect(blade).toBeVisible();
  await expect(blade.getByRole("separator")).toBeHidden();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  await done();
});

test("任務頁：標題欄在各寬度 (含面板開啟) 至少 200px，比其他欄寬；次要欄位先隱藏", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  for (const [w, blade] of [[900, true], [900, false], [1000, false], [1200, false], [1300, true], [1440, true]] as const) {
    await page.setViewportSize({ width: w, height: 800 });
    await page.goto(blade ? "/#/tasks?id=12" : "/#/tasks");
    await expect(page.locator("td.tk-title").first()).toBeVisible();
    const cols = await page.evaluate(() => [...document.querySelectorAll("table.grid thead th")].map((th) => [th.textContent ?? "", th.getBoundingClientRect().width] as const));
    const title = cols.find(([t]) => t === "標題")![1];
    expect(title, `${w} ${blade}`).toBeGreaterThanOrEqual(200);
    for (const [t, width] of cols) if (t !== "標題") expect(width, `${w} ${blade} ${t}`).toBeLessThan(title);
  }
  await done();
});

test("任務：不在清單 (最新 200 筆) 內的舊任務，以網址開啟或以關鍵字 (伺服器篩選) 找得到", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/#/tasks?id=3");
  const blade = page.getByRole("complementary", { name: "詳細" });
  await expect(blade.getByRole("heading", { level: 2 })).toHaveText("很久以前的任務");
  await expect(blade).toContainText("完成");
  // 不存在的任務
  await page.goto("/#/tasks?id=999");
  await expect(blade).toContainText("找不到任務 #999");
  // 關鍵字送到伺服器 (停止輸入後)，清單出現舊任務
  await page.goto("/#/tasks");
  await page.getByRole("combobox", { name: "狀態" }).click();
  await page.getByRole("option", { name: "全部" }).click();
  const req = page.waitForRequest((r) => /\/api\/tasks\?status=all&q=%E5%BE%88%E4%B9%85$/.test(r.url()));
  await page.getByPlaceholder("依標題篩選").fill(" 很久 ");
  await req;
  await expect(page.locator("tbody tr")).toHaveCount(1);
  await expect(page.locator("td.tk-title")).toHaveText("很久以前的任務");
  await done();
});

test("對話框：內容比視窗高時，標題與按鈕固定在視窗內，只有內容捲動", async ({ page }) => {
  const done = await guard(page);
  await page.setViewportSize({ width: 1280, height: 600 });
  await login(page);
  await page.goto("/#/tasks");
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "由 MR 或 Issue 建立" }).click();
  const dlg = page.getByRole("dialog", { name: "由 MR 或 Issue 建立任務" });
  // 先送出一次：每個欄位都顯示錯誤，內容變高
  await dlg.getByRole("button", { name: "建立任務" }).click();
  await page.setViewportSize({ width: 1280, height: 420 });
  const body = dlg.locator(".dialog-b");
  await expect.poll(() => body.evaluate((e) => e.scrollHeight > e.clientHeight)).toBe(true);
  const inView = async (sel: string) => {
    const b = (await dlg.locator(sel).first().boundingBox())!;
    return b.y >= 0 && b.y + b.height <= 420;
  };
  expect(await inView(".dialog-h h2")).toBe(true);
  expect(await inView(".dialog-f")).toBe(true);
  // 對話框本身不捲動；捲動內容後標題與按鈕仍在原位
  expect(await dlg.evaluate((d) => d.scrollHeight <= d.clientHeight + 1)).toBe(true);
  const before = (await dlg.getByRole("button", { name: "建立任務" }).boundingBox())!.y;
  await body.evaluate((e) => {
    e.scrollTop = e.scrollHeight;
  });
  expect((await dlg.getByRole("button", { name: "建立任務" }).boundingBox())!.y).toBe(before);
  expect(await inView(".dialog-h h2")).toBe(true);
  // 按鈕仍可送出表單 (在 <form> 內)
  await dlg.getByLabel("專案").fill("group/app");
  await dlg.getByLabel("MR (iid)").fill("7");
  await dlg.getByLabel(/^內容/).fill("x");
  const req = page.waitForRequest((r) => r.url().endsWith("/api/tasks/mr"));
  await dlg.getByRole("button", { name: "建立任務" }).click();
  expect((await req).postDataJSON()).toMatchObject({ project: "group/app", iid: 7 });
  await expect(dlg).toBeHidden();

  // 確認對話框 (事實表) 也一樣：短視窗時按鈕仍看得到
  await page.setViewportSize({ width: 1280, height: 300 });
  await page.goto("/#/environments");
  await page.getByRole("button", { name: "轉送 default 的 5173", exact: true }).click();
  await page.getByRole("menuitem", { name: "永久轉送 default 的 5173" }).click();
  const confirm = page.getByRole("dialog", { name: "永久轉送" });
  const cb = (await confirm.getByRole("button", { name: "確認永久轉送" }).boundingBox())!;
  expect(cb.y + cb.height).toBeLessThanOrEqual(300);
  expect(await confirm.locator(".dialog-b").evaluate((e) => e.scrollHeight > e.clientHeight)).toBe(true);
  await confirm.getByRole("button", { name: "取消" }).click();
  await done();
});

test("設定 → WebUI 沒有自動重新整理的選項；舊版存的 uran.refreshSeconds 不影響 (只有串流，不輪詢)", async ({ page }) => {
  const done = await guard(page);
  await page.clock.install();
  await login(page);
  await page.evaluate(() => localStorage.setItem("uran.refreshSeconds", "5"));
  await page.goto("/#/settings/webui");
  await expect(page.getByRole("region", { name: "這個瀏覽器的設定" })).toHaveCount(0);
  await expect(page.getByRole("combobox", { name: "自動重新整理" })).toHaveCount(0);
  await page.goto("/#/");
  await expect(page.getByRole("heading", { name: "總覽" })).toBeVisible();
  // 等第一次載入的請求都到了再開始算 (機器忙時標題先出現)
  const taken = async () => ((await (await page.request.get("/__e2e/requests?clear=1")).json()) as unknown[]).length;
  await expect.poll(taken, { intervals: [500] }).toBe(0);
  await page.clock.runFor(60_000);
  const reqs = (await (await page.request.get("/__e2e/requests")).json()) as { method: string; path: string }[];
  expect(reqs.filter((r) => r.method === "GET")).toEqual([]);
  await done();
});

test("下拉與提示不產生卷軸：對話框內開啟下拉、頂端列與 widget 的提示、widget 的長名稱", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  // 新增 Agent 的 Environment 下拉：對話框內容不變成可捲動，卡片在按鈕下方且在視窗內
  await page.goto("/#/agents");
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "新增 Agent" }).click();
  const dlg = page.getByRole("dialog", { name: "新增 Agent" });
  const body = dlg.locator(".dialog-b");
  const scrolls = () => body.evaluate((e) => e.scrollHeight > e.clientHeight || e.scrollWidth > e.clientWidth);
  expect(await scrolls()).toBe(false);
  const combo = page.getByRole("combobox", { name: "環境", exact: true });
  await combo.click();
  const pop = page.getByRole("listbox", { name: "環境" });
  await expect(pop).toBeVisible();
  expect(await scrolls()).toBe(false);
  const b = (await combo.boundingBox())!;
  const p = (await pop.boundingBox())!;
  expect(Math.abs(p.y - (b.y + b.height + 4))).toBeLessThan(1);
  expect(Math.abs(p.x - b.x)).toBeLessThan(1);
  // 選取仍正常
  await pop.getByRole("option").last().click();
  await expect(pop).toBeHidden();
  await dlg.getByRole("button", { name: "取消" }).click();

  // 總覽：widget 沒有水平卷軸 (長的專案路徑以省略號截斷)
  await page.goto("/#/");
  await settle(page);
  const overflowX = () => page.evaluate(() => [...document.querySelectorAll(".ov-scroll, .page-body")].filter((e) => e.scrollWidth > e.clientWidth + 1).map((e) => e.className));
  expect(await overflowX()).toEqual([]);
  // 長條的每格提示 (最右邊的一格)：在視窗內，不撐大 widget
  const tip = page.locator(".tip-layer");
  const cell = page.locator(".ov-bartips .tip").last();
  await cell.scrollIntoViewIfNeeded();
  await cell.hover();
  await expect(tip).toHaveText((await cell.getAttribute("data-tip"))!);
  await expect(tip).toBeVisible();
  const t = (await tip.boundingBox())!;
  const vw = await page.evaluate(() => document.documentElement.clientWidth);
  expect(t.x).toBeGreaterThanOrEqual(8);
  expect(t.x + t.width).toBeLessThanOrEqual(vw - 8 + 0.5);
  await expect(tip).toHaveText((await cell.getAttribute("data-tip"))!);
  expect(await overflowX()).toEqual([]);
  // 移開收起
  await page.mouse.move(1, 1);
  await expect(tip).toBeHidden();
  await done();
});

test("回覆的審查：markdown 的安全預覽 (HTML、圖片、非 https 的連結只是文字)、編輯後核准送出編輯的內容；CSP 不放寬也沒有違規", async ({ page }) => {
  const done = await guard(page);
  await page.request.get("/__e2e/approvals?reset=1&reply=1");
  await login(page);
  await page.goto("/#/approvals");
  const card = page.locator("article.ap-card").filter({ has: page.getByRole("heading", { name: "回覆審查", exact: true }) });
  await expect(card).toHaveClass(/ap-medium/);
  // 核准前一定先開審查對話框
  await card.getByRole("button", { name: "審查並核准" }).click();
  const dlg = page.getByRole("dialog", { name: "審查回覆" });
  const preview = dlg.locator(".reply-preview");
  await expect(preview.locator("h4.md-h2")).toHaveText("修改建議");
  await expect(preview.locator("strong")).toHaveText("請補上測試");
  // 連結只有 https 的兩個：文件，與圖片語法 (image 規則關閉，剩下 `!` 與 https 的連結，不載入圖片)
  await expect(preview.locator("a")).toHaveCount(2);
  await expect(preview.locator("a").nth(1)).toHaveAttribute("href", "https://x.example/a.png");
  const link = preview.locator("a").first();
  await expect(link).toHaveAttribute("href", "https://docs.example.com/testing");
  await expect(link).toHaveAttribute("rel", "noopener noreferrer");
  await expect(link).toHaveAttribute("target", "_blank");
  await expect(preview.locator("script, img, iframe, [onerror]")).toHaveCount(0);
  await expect(preview).toContainText("<script>alert(1)</script>");
  await expect(preview).toContainText("危險");
  expect((await page.request.get("/__e2e/decided").then((r) => r.json())).length).toBe(0);
  // 編輯：預覽跟著更新，核准送出編輯後的內容
  await dlg.getByRole("button", { name: "編輯", exact: true }).click();
  await dlg.getByLabel("回覆內容").fill("改過的 **回覆**");
  await expect(preview.locator("strong")).toHaveText("回覆");
  await dlg.getByRole("button", { name: "核准編輯後的回覆" }).click();
  await expect(dlg).toBeHidden();
  await expect(page.getByText(/^已核准 #\d+ .+：the reply will be posted by the GitLab bot$/)).toBeVisible();
  expect(await page.request.get("/__e2e/decided").then((r) => r.json())).toEqual([{ id: 30, verb: "approve", text: "改過的 **回覆**" }]);
  await done();
});

test("回覆審查：編輯後的內容像金鑰時先詢問，取消保留修改，確認後送出", async ({ page }) => {
  await page.request.get("/__e2e/approvals?reset=1&reply=1");
  await login(page);
  await page.goto("/#/approvals");
  const card = page.locator("article.ap-card").filter({ has: page.getByRole("heading", { name: "回覆審查", exact: true }) });
  await card.getByRole("button", { name: "審查並核准" }).click();
  const dlg = page.getByRole("dialog", { name: "審查回覆" });
  await dlg.getByRole("button", { name: "編輯", exact: true }).click();
  await dlg.getByLabel("回覆內容").fill("格式：\n\nglpat-example");
  await dlg.getByRole("button", { name: "核准編輯後的回覆" }).click();
  const ask = page.getByRole("dialog", { name: "內容像金鑰" });
  await expect(ask).toContainText("回覆第 3 行");
  await ask.getByRole("button", { name: "取消" }).click();
  await expect(ask).toHaveCount(0);
  await expect(dlg.getByLabel("回覆內容")).toHaveValue("格式：\n\nglpat-example");
  expect(await page.request.get("/__e2e/decided").then((r) => r.json())).toEqual([]);
  await dlg.getByRole("button", { name: "核准編輯後的回覆" }).click();
  await ask.getByRole("button", { name: "仍要送出" }).click();
  await expect(dlg).toBeHidden();
  expect(await page.request.get("/__e2e/decided").then((r) => r.json())).toEqual([{ id: 30, verb: "approve", text: "格式：\n\nglpat-example" }]);
});

test("draft note 的來源：別的或已結束任務的標示、只送出本任務的、全部送出時列出可能過時的；鈴鐺提醒待送出", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.request.get("/__e2e/drafts?pending=1");
  await page.goto("/#/");
  const bell = page.getByRole("banner").getByRole("button", { name: /^待處理/ });
  await bell.click();
  const row = page.getByRole("region", { name: "待處理" }).locator("li", { hasText: "MR 上有 2 則 bot 的 draft note 待送出" });
  await row.getByRole("link", { name: "查看" }).click();
  await expect(page).toHaveURL(/#\/tasks\?id=12$/);
  const section = page.getByRole("region", { name: "Bot 的 draft note" });
  await section.getByRole("button", { name: "檢視 draft note" }).click();
  const items = section.locator(".tk-draft-list > li");
  await expect(items).toHaveCount(2);
  await expect(items.first().locator(".tk-draft-origin")).toHaveCount(0);
  await expect(items.nth(1).locator(".tk-draft-origin")).toHaveText("任務 #9 (已結束)");
  // 全部送出：確認對話框列出可能過時的 draft；取消不送出
  await section.getByRole("button", { name: "全部送出" }).click();
  let dlg = page.getByRole("dialog", { name: "送出 draft note" });
  await expect(dlg).toContainText("其中 1 則不屬於這個任務或任務已結束");
  await expect(dlg.locator(".risk-facts")).toContainText("任務 #9 (已結束)");
  await expect(dlg.locator(".risk-facts")).toContainText("src/login.ts:42：這裡要檢查 null");
  await dlg.getByRole("button", { name: "取消" }).click();
  expect(await page.request.get("/__e2e/drafts").then((r) => r.json())).toEqual([]);
  // 只送出本任務的：不含別的任務留下的
  await section.getByRole("button", { name: "只送出本任務的 1 則" }).click();
  dlg = page.getByRole("dialog", { name: "送出 draft note" });
  await expect(dlg).not.toContainText("不屬於這個任務");
  await dlg.getByRole("button", { name: "送出", exact: true }).click();
  await expect(page.getByText("已送出 1 則 draft note")).toBeVisible();
  expect(await page.request.get("/__e2e/drafts").then((r) => r.json())).toEqual([[101]]);
  await expect(items).toHaveCount(1);
  await expect(section.getByRole("button", { name: /只送出本任務的/ })).toHaveCount(0);
  await page.request.get("/__e2e/reset");
  await done();
});

test("MR 任務的 draft note：純文字列出、刪除與全部送出都先確認 (取消不送出)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/tasks?id=12");
  const section = page.getByRole("region", { name: "Bot 的 draft note" });
  await section.getByRole("button", { name: "檢視 draft note" }).click();
  const items = section.locator(".tk-draft-list > li");
  await expect(items).toHaveCount(2);
  await expect(items.first().locator("pre")).toHaveText("LGTM <b>x</b>");
  await expect(items.first().locator("b")).toHaveCount(0);
  await expect(items.nth(1)).toContainText("src/login.ts:42");
  // 刪除：取消不送出，確認後刪除
  await items.first().getByRole("button", { name: "刪除" }).click();
  let dlg = page.getByRole("dialog", { name: "刪除 draft note" });
  await dlg.getByRole("button", { name: "取消" }).click();
  await expect(items).toHaveCount(2);
  await items.first().getByRole("button", { name: "刪除" }).click();
  dlg = page.getByRole("dialog", { name: "刪除 draft note" });
  await dlg.getByRole("button", { name: "刪除" }).click();
  await expect(items).toHaveCount(1);
  // 全部送出：確認的事實寫明會公開；只送出列出的 id (列出之後才在 GitLab 新增的不送出)
  await section.getByRole("button", { name: "全部送出" }).click();
  dlg = page.getByRole("dialog", { name: "送出 draft note" });
  await expect(dlg).toContainText("無法改回 draft");
  await page.request.get("/__e2e/drafts?add=1");
  await dlg.getByRole("button", { name: "全部送出" }).click();
  await expect(page.getByText("已送出 1 則 draft note")).toBeVisible();
  expect(await page.request.get("/__e2e/drafts").then((r) => r.json())).toEqual([[102]]);
  await expect(items).toHaveCount(1);
  await expect(items.first().locator("pre")).toHaveText("新增的 201");
  // 中途失敗：顯示已送出 n／N 與原因，提示重新載入
  await page.request.get("/__e2e/drafts?add=1&fail=1");
  await section.getByRole("button", { name: "重新整理" }).click();
  await expect(items).toHaveCount(2);
  await section.getByRole("button", { name: "全部送出" }).click();
  await page.getByRole("dialog", { name: "送出 draft note" }).getByRole("button", { name: "全部送出" }).click();
  await expect(page.getByRole("alert").filter({ hasText: /已送出 1／2 則.*HTTP 502.*重新載入/ })).toBeVisible();
  await expect(items).toHaveCount(1);
  // 超過顯示上限 (20 則)：停用全部送出，以提示說明
  await page.request.get("/__e2e/drafts?add=20");
  await section.getByRole("button", { name: "重新整理" }).click();
  await expect(items).toHaveCount(20);
  await expect(section.getByText("只列出前 20 則 (共 21 則)")).toBeVisible();
  await expect(section.getByRole("button", { name: "全部送出" })).toBeDisabled();
  await expect(section.getByRole("img", { name: /超過 20 則時無法一次送出/ })).toBeVisible();
  await page.request.get("/__e2e/reset");
  await done();
});

test("左側對話清單的「⋯」選單：不被下一列蓋住；下方放不下時往上展開", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  for (const t of ["第一段對話：很長很長很長很長很長很長的標題", "第二段"]) {
    await page.goto("/#/chats/new");
    const first = page.getByRole("textbox", { name: "第一句" });
    await first.fill(t);
    await first.press("Enter");
    await expect(page).not.toHaveURL(/#\/chats\/new$/);
  }
  const rows = page.locator(".navc-li");
  await expect(rows).toHaveCount(2);
  // 第一列的選單蓋過第二列：選單項目的中心點是選單自己 (不是下一列的文字)
  await rows.first().hover();
  await rows.first().getByRole("button", { name: /的操作$/ }).click();
  const item = page.getByRole("menuitem", { name: "改名" });
  const b = (await item.boundingBox())!;
  expect(await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.closest("[role=menu]") !== null, { x: b.x + b.width / 2, y: b.y + b.height / 2 })).toBe(true);
  await page.keyboard.press("Escape");
  // 視窗矮：最後一列的選單往上展開，整個在視窗內
  await page.setViewportSize({ width: 1280, height: 380 });
  await rows.last().hover();
  const btn = rows.last().getByRole("button", { name: /的操作$/ });
  await btn.click();
  const menu = page.getByRole("menu", { name: /的操作$/ });
  const m = (await menu.boundingBox())!;
  expect(m.y + m.height).toBeLessThanOrEqual((await btn.boundingBox())!.y + 1);
  expect(m.y).toBeGreaterThanOrEqual(0);
  await page.keyboard.press("Escape");
  await page.request.get("/__e2e/reset");
  await done();
});

test("再開最近開過的對話：先顯示記住的內容，只讀之後的事件 (不從頭讀)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  const ids: string[] = [];
  for (const t of ["第一段", "第二段"]) {
    await page.goto("/#/chats/new");
    const first = page.getByRole("textbox", { name: "第一句" });
    await first.fill(t);
    await first.press("Enter");
    await expect(page).not.toHaveURL(/#\/chats\/new$/);
    ids.push(/#\/chats\/([^/?]+)/.exec(page.url())![1]!);
  }
  await expect(page.locator(".ch-body .empty")).toHaveCount(0);
  const reads: string[] = [];
  page.on("request", (r) => {
    const u = new URL(r.url());
    if (u.pathname === "/api/chats/events" && u.searchParams.get("id") === ids[0]) reads.push(u.searchParams.get("after") ?? "");
  });
  await page.goto(`/#/chats/${ids[0]}`);
  await expect(page.locator("main h1")).toHaveText("第一段");
  await page.goto(`/#/chats/${ids[1]}`);
  await expect(page.locator("main h1")).toHaveText("第二段");
  reads.length = 0;
  await page.goto(`/#/chats/${ids[0]}`);
  // 標題與內容立即出現 (沒有載入中的骨架)
  await expect(page.locator("main h1")).toHaveText("第一段");
  await expect(page.locator(".ch-body .skel")).toHaveCount(0);
  await expect(page.locator(".ch-body")).not.toHaveAttribute("aria-busy", "true");
  await expect.poll(() => reads.length).toBeGreaterThan(0);
  expect(reads.every((a) => Number(a) > 0)).toBe(true);
  await page.request.get("/__e2e/reset");
  await done();
});

for (const w of [1440, 820, 390]) {
  test(`Environments (寬 ${w})：port 與轉送的按鈕都在卡片內`, async ({ page }) => {
    await page.setViewportSize({ width: w, height: 900 });
    await login(page);
    await page.goto("/#/environments");
    await expect(page.locator(".env-fwds .env-act .btn").first()).toBeVisible();
    for (const g of await page.locator(".env-fwd-g > div").all()) expect(await g.evaluate((e) => e.scrollWidth - e.clientWidth)).toBeLessThanOrEqual(0);
  });
}

test("長標題以省略號截斷；任務面板的副標題一行；GitLab 分頁列有左右留白", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await login(page);
  await page.goto("/#/tasks?id=12&status=all");
  expect((await page.locator(".blade-sub").boundingBox())!.height).toBeLessThan(40);
  // 開著面板時清單窄：標題兩行，超過的省略
  expect(await page.locator("td.tk-title .lnk").first().evaluate((e) => getComputedStyle(e).webkitLineClamp)).toBe("2");
  // 省略號只畫在 block 容器 (flex 只會切斷)
  await page.goto("/#/tasks?status=all");
  await expect(page.locator(".blade")).toHaveCount(0);
  expect(await page.locator("td.tk-title .lnk").first().evaluate((e) => getComputedStyle(e).display)).toBe("inline-block");
  await page.goto("/#/gitlab");
  const main = (await page.locator("#main").boundingBox())!;
  // 只有一頁：沒有換頁鈕
  await expect(page.locator(".gl-pager .btn")).toHaveCount(0);
  expect((await page.locator(".gl-pager > *").first().boundingBox())!.x - main.x).toBeGreaterThanOrEqual(12);
});

test("桌面開啟任務面板：流程改三欄以下，內容不被切掉；來源與事件為中文", async ({ page }) => {
  await login(page);
  await page.setViewportSize({ width: 1366, height: 800 });
  await page.goto("/#/tasks?id=12");
  const blade = page.locator(".blade");
  await expect(blade.locator(".tk-ev").first()).toHaveText("建立");
  await expect(blade.locator(".kv dd").first()).toHaveText("GitLab");
  const flow = page.getByRole("list", { name: "流程" });
  const cells = await flow.locator("> li").evaluateAll((els) => els.map((e) => ({ x: Math.round(e.getBoundingClientRect().x), over: e.scrollWidth - e.clientWidth })));
  expect(new Set(cells.map((c) => c.x)).size).toBeLessThanOrEqual(3);
  for (const c of cells) expect(c.over).toBeLessThanOrEqual(0);
});

test("1440 px 開著任務面板：指令列一行，沒有留在行尾的分隔線", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await login(page);
  await page.goto("/#/tasks?id=12");
  await expect(page.locator(".blade")).toBeVisible();
  const bar = page.locator(".has-blade > .page > .cmdbar");
  const refresh = bar.getByRole("button", { name: "重新整理" });
  await expect(refresh).toBeVisible();
  const tops = await bar.locator("button").evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().top)));
  expect(new Set(tops).size).toBe(1);
  await page.locator(".has-blade > .page").screenshot({ path: "test-results/tasks-blade-1440.png" });
});

test("主機稽核：「原文」不撐高列；觸控的點擊區仍至少 44 px", async ({ page }) => {
  await login(page);
  await page.goto("/#/audit/host");
  const raw = page.locator(".au-raw-btn").first();
  await expect(raw).toBeVisible();
  await page.screenshot({ path: "test-results/audit-host.png" });
  // 有沒有按鈕，列高都一樣
  const heights = await page.locator("main table.grid tbody tr", { has: page.locator(".au-raw-btn") }).first().evaluate((tr) => {
    const before = tr.getBoundingClientRect().height;
    const b = tr.querySelector<HTMLElement>(".au-raw-btn")!;
    b.hidden = true;
    const after = tr.getBoundingClientRect().height;
    b.hidden = false;
    return [before, after];
  });
  expect(heights[0]).toBe(heights[1]);
  await page.setViewportSize({ width: 390, height: 844 });
  await expect.poll(async () => (await raw.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(44);
});

test("ⓘ 與旁邊的文字置中，不把表頭往下推", async ({ page }) => {
  await login(page);
  for (const hash of ["#/settings/registries", "#/settings/network"]) {
    await page.goto(`/${hash}`);
    const th = page.locator("main th", { has: page.locator(".set-info") }).first();
    await expect(th).toBeVisible();
    await page.screenshot({ path: `test-results/info-${hash.split("/").pop()}.png` });
    const m = await page.evaluate(() => {
      const mid = (r: DOMRect) => (r.top + r.bottom) / 2;
      const text = (el: Element) => {
        const n = [...el.childNodes].find((c) => c.nodeType === Node.TEXT_NODE && c.textContent!.trim() !== "") ?? el;
        const r = document.createRange();
        r.selectNodeContents(n);
        return mid(r.getBoundingClientRect());
      };
      const th = document.querySelector("main th:has(.set-info)")!;
      const other = [...th.parentElement!.children].find((c) => !c.querySelector(".set-info, input, button") && c.textContent!.trim() !== "");
      return { info: mid(th.querySelector(".set-info")!.getBoundingClientRect()) - text(th), other: other ? text(other) - text(th) : 0 };
    });
    expect(Math.abs(m.info), hash).toBeLessThanOrEqual(1.5);
    expect(Math.abs(m.other), hash).toBeLessThanOrEqual(1);
  }
});

test("Claude 檔案的整頁編輯：ⓘ 在編輯欄的標籤旁；Agent 的 Tool 標題只出現一次", async ({ page }) => {
  await login(page);
  for (const file of ["memory", "settings", "statusline"]) {
    await page.goto(`/#/settings/claude/${file}`);
    const label = page.locator(".cl-full .field-l");
    await expect(label).toContainText("內容");
    await expect(label.locator(".set-info")).toHaveCount(1);
    await expect(page.locator(".cl-full > .set-info")).toHaveCount(0);
  }
  await page.screenshot({ path: "test-results/claude-full.png" });
  await page.goto("/#/agents/main?section=tools");
  const legend = page.getByRole("group", { name: "關掉的內建 tool" }).locator("legend");
  await expect(legend).toHaveClass("sr-only");
  await expect(page.getByRole("heading", { name: /^關掉的內建 tool/ })).toBeVisible();
  await page.screenshot({ path: "test-results/agent-tools.png" });
});

test("核准：在對話的右分割依清單的寬度排，標題與內容用整個寬度，按鈕在下方", async ({ page }) => {
  const done = await guard(page);
  const at = (min: number) => new Date(Date.now() + min * 60_000).toISOString();
  const sha = "0123456789abcdef0123456789abcdef01234567";
  const summary = `push uran/fix-login (${sha}) to group/app: 3 commits, changes 1 CI file; CI config: ".gitlab-ci.yml"`;
  await page.route(/\/api\/approvals(\?|$)/, (r) => r.fulfill({ json: [{ id: 90, action: "push ci", agent: "main", task_id: 0, summary, status: "pending", created: at(-1), expires: at(1430) }] }));
  await page.route("**/api/stream", (r) => r.fulfill({ contentType: "text/event-stream", body: "" }));
  await page.setViewportSize({ width: 1280, height: 800 });
  await login(page);
  const card = page.locator("article.ap-card");
  const layout = () =>
    card.evaluate((el) => {
      const box = (q: string) => el.querySelector(q)!.getBoundingClientRect();
      return { below: box(".ap-f").top >= box(".ap-c").bottom, width: box(".ap-c").width / el.clientWidth };
    });
  await page.goto("/#/approvals");
  await expect(card).toBeVisible();
  expect((await layout()).below).toBe(false);
  await page.request.get("/__e2e/coordinator");
  await page.goto("/#/chats/00000000-0000-4000-8000-000000000001?side=approvals");
  await expect(card).toBeVisible();
  const side = await layout();
  expect(side.below).toBe(true);
  expect(side.width).toBeGreaterThan(0.85);
  await done();
});

test("網頁放大 (觸控板點兩下、兩指縮放)：版面不變矮，縮回後相同", async ({ page }) => {
  await login(page);
  const app = () => page.evaluate(() => ({ scale: visualViewport!.scale, h: document.querySelector(".app")!.getBoundingClientRect().height, ch: document.documentElement.clientHeight }));
  const cdp = await page.context().newCDPSession(page);
  for (const r of ["#/", "#/chats"]) {
    await page.goto(`/${r}`);
    await expect(page.locator("main h1")).toHaveCount(1);
    const before = await app();
    expect(before.h, r).toBe(before.ch);
    await cdp.send("Input.synthesizePinchGesture", { x: 500, y: 300, scaleFactor: 2, gestureSourceType: "mouse" });
    await expect.poll(async () => (await app()).scale).toBeCloseTo(2, 2);
    await settle(page);
    expect((await app()).h, r).toBe(before.h);
    await cdp.send("Emulation.setPageScaleFactor", { pageScaleFactor: 1 });
    await expect.poll(async () => (await app()).scale).toBe(1);
    expect((await app()).h, r).toBe(before.h);
  }
});
