import { expect, test, type Locator, type Page } from "@playwright/test";
import { openUserPage, settle, track } from "./settle";

const USER = "uran";
const PASSWORD = "correct horse battery";
const BASE = "http://localhost:4781";
/** e2e/server.mjs 在 PORT+1 起的「localhost 的其他伺服器」 */
const OTHER = "http://localhost:4782";
const TOKEN_KEY = "uran.csrf";
const ROUTES = [
  "#/",
  "#/agents",
  "#/chats",
  "#/tasks",
  "#/approvals",
  "#/environments",
  "#/system",
  "#/audit/summary",
  "#/audit/host",
  "#/audit/tasks",
  "#/audit/tools",
  "#/audit/rejected",
  "#/audit/hosts",
  "#/audit/packages",
  "#/audit/runs",
  "#/audit/daemon",
  "#/settings/general",
  "#/settings/agent",
  "#/settings/modes",
  "#/settings/queue",
  "#/settings/gitlab",
  "#/settings/gitlab-mr",
  "#/settings/gitlab-push",
  "#/settings/github",
  "#/settings/permissions",
  "#/settings/rules",
  "#/settings/db",
  "#/settings/features",
  "#/settings/webui",
  "#/settings/network",
  "#/settings/packages",
  "#/settings/secrets",
  "#/settings/claude",
  "#/settings/mirror",
  "#/settings/cleanup",
  "#/settings/version",
];

type Watch = { console: string[]; errors: string[]; dialogs: string[] };

/** 收集 CSP 違規 (securitypolicyviolation 事件)、console 錯誤、未處理例外與 alert */
async function watch(page: Page): Promise<Watch> {
  const w: Watch = { console: [], errors: [], dialogs: [] };
  await page.addInitScript(() => {
    const list: string[] = [];
    (window as unknown as { __csp: string[] }).__csp = list;
    document.addEventListener("securitypolicyviolation", (e) => {
      list.push(`${e.effectiveDirective} ${e.blockedURI}`);
    });
  });
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") w.console.push(m.text());
  });
  page.on("pageerror", (e) => w.errors.push(String(e)));
  page.on("dialog", async (d) => {
    w.dialogs.push(d.message());
    await d.dismiss();
  });
  return w;
}

async function violations(page: Page): Promise<string[]> {
  return page.evaluate(() => (window as unknown as { __csp?: string[] }).__csp ?? []);
}

async function expectClean(page: Page, w: Watch) {
  expect(await violations(page)).toEqual([]);
  // 測試刻意觸發的 400 (伺服器驗證失敗) 與 401 (未登入、密碼錯誤) 之外，不可有任何 console 錯誤
  expect(w.console.filter((m) => !/^Failed to load resource: the server responded with a status of 40[01] /.test(m))).toEqual([]);
  expect(w.errors).toEqual([]);
  expect(w.dialogs).toEqual([]);
}

type Req = { method: string; path: string; poll: boolean | null };

/** e2e/server.mjs 收到的 API 請求 (clear：取得後清空) */
async function requests(page: Page, clear = false): Promise<Req[]> {
  const r = await page.request.get(`/__e2e/requests${clear ? "?clear=1" : ""}`);
  return (await r.json()) as Req[];
}

test.beforeEach(({ page }) => track(page));

test.afterEach(async ({ request }) => {
  // 假伺服器的回應延遲 (載入中、送出中的測試) 不影響其他測試
  await request.get("/__e2e/delay?clear=1");
});

/** 假伺服器的回應延遲 (ms=0 取消) */
async function delay(page: Page, method: "GET" | "POST", path: string, ms: number) {
  await page.request.get(`/__e2e/delay?method=${method}&path=${encodeURIComponent(path)}&ms=${ms}`);
}

/** 開啟使用者選單 (頂列右上) */
async function openUserMenu(page: Page) {
  await page.getByRole("button", { name: "使用者選單" }).click();
  await expect(page.getByRole("menu", { name: "使用者選單" })).toBeVisible();
}

/** 自製下拉：點開 combobox 後點選項 */
async function choose(scope: Page | Locator, name: string, option: string) {
  await scope.getByRole("combobox", { name, exact: true }).click();
  await scope.getByRole("option", { name: option, exact: true }).click();
}

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill(USER);
  await page.getByLabel("密碼").fill(PASSWORD);
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

test("頁面帶有 CSP 與每次不同的 nonce，script/link 都是帶 nonce 與 SRI 的外部檔", async ({ request }) => {
  const a = await request.get("/");
  const b = await request.get("/");
  const cspA = a.headers()["content-security-policy"] ?? "";
  expect(cspA).toContain("require-trusted-types-for 'script'");
  expect(cspA).toContain("trusted-types 'none'");
  const nonceA = /'nonce-([^']+)'/.exec(cspA)?.[1];
  const nonceB = /'nonce-([^']+)'/.exec(b.headers()["content-security-policy"] ?? "")?.[1];
  expect(nonceA).toBeTruthy();
  expect(nonceA).not.toBe(nonceB);
  const html = await a.text();
  const n = (nonceA ?? "").replace(/[.*+?^${}()|[\]\\/]/g, "\\$&");
  expect(html).toMatch(new RegExp(`<script type="module" crossorigin nonce="${n}" integrity="sha384-[^"]+" src="/assets/[^"]+\\.js"></script>`));
  expect(html).toMatch(new RegExp(`<link rel="stylesheet" crossorigin nonce="${n}" integrity="sha384-[^"]+" href="/assets/[^"]+\\.css">`));
  // 沒有 inline script、inline style、style 屬性、on* 屬性
  expect(html).not.toMatch(/<script(?![^>]*\bsrc=)[^>]*>/);
  expect(html).not.toMatch(/<style/);
  expect(html).not.toMatch(/\sstyle=/);
  expect(html).not.toMatch(/\son[a-z]+=/i);
});

test("每頁載入都沒有 CSP 違規", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  for (const r of ROUTES) {
    await page.goto(`/${r}`);
    await expect(page.locator("main h1")).toHaveCount(1);
    await settle(page);
  }
  // 對話框與右側面板
  await page.goto("/#/tasks");
  await page.getByRole("button", { name: "新增" }).click();
  await expect(page.getByRole("dialog", { name: "新增任務" })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.getByRole("link", { name: "整理 roadmap" }).click();
  await expect(page.getByRole("complementary", { name: "詳細" })).toBeVisible();
  await page.goto("/#/approvals");
  await expect(page.locator(".ap-card pre")).toContainText("allow_failure");
  // Agent 與 Environment 的編輯頁 (整頁)、刪除的確認
  await page.goto("/#/agents");
  await page.getByRole("link", { name: "main 的詳細" }).click();
  await expect(page.getByRole("form", { name: "Agent 設定" })).toBeVisible();
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "刪除 Agent" }).click();
  await expect(page.getByRole("dialog", { name: "刪除 Agent" })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.goto("/#/environments");
  await page.getByRole("link", { name: "web", exact: true }).click();
  await expect(page.getByRole("form", { name: "環境設定" })).toBeVisible();
  await page.goto("/#/environments/_new");
  await expect(page.locator("main h1")).toHaveText("新增環境");
  // 收合導覽
  await page.getByRole("button", { name: "收合導覽" }).click();
  // 頂列的選單與主題切換
  await openUserMenu(page);
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: /^主題/ }).click();
  await page.getByRole("menuitemradio", { name: "深色" }).click();
  await page.getByRole("button", { name: /^主題/ }).click();
  await page.getByRole("menuitemradio", { name: "系統" }).click();
  // 每頁筆數
  await page.goto("/#/audit/host");
  await page.getByLabel("每頁筆數").selectOption("20");
  await expect(page.locator("table.grid tbody tr:not(.au-day)")).toHaveCount(20);
  await expectClean(page, w);
});

test("登入流程：格式錯誤、密碼錯誤、成功、重新整理保留、登出", async ({ page }) => {
  const w = await watch(page);
  await page.goto("/");
  await expect(page.locator("img[src='/uran-logo.svg']")).toBeVisible();

  // 前端格式檢查 (密碼不足 12 字元)：不送出
  let posted = 0;
  page.on("request", (r) => {
    if (r.url().endsWith("/api/login")) posted++;
  });
  await page.getByLabel("帳號").fill(USER);
  await page.getByLabel("密碼").fill("short");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.getByRole("alert")).toHaveText("帳號或密碼錯誤");
  expect(posted).toBe(0);

  // 伺服器回 401
  await page.getByLabel("密碼").fill("wrong password!!");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.getByRole("alert")).toHaveText("帳號或密碼錯誤");
  expect(posted).toBe(1);

  await page.getByLabel("密碼").fill(PASSWORD);
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.getByRole("heading", { name: "總覽" })).toBeVisible();
  // 頂列只顯示頭像 (名稱在 title 與選單內)
  await expect(page.locator(".hdr-user")).toHaveAttribute("title", USER);
  await expect(page.locator(".hdr-user")).toHaveAttribute("aria-label", "使用者選單");
  await expect(page.locator(".hdr-user")).not.toContainText(USER);
  await expect(page.locator(".hdr-user .avatar")).toHaveText(USER.slice(0, 1).toUpperCase());

  // token 只在 localStorage (固定的 key；所有分頁共用)；sessionStorage 沒有
  const urls: string[] = [];
  page.on("request", (r) => urls.push(r.url()));
  const stored = () => page.evaluate(() => ({ local: { ...localStorage } as Record<string, string>, session: JSON.stringify({ ...sessionStorage }) }));
  const s1 = await stored();
  const token = s1.local[TOKEN_KEY] ?? "";
  expect(token).toMatch(/^[0-9a-f]{64}$/);
  expect(s1.session).not.toContain(token);

  // 重新整理：從 localStorage 讀回 token，GET /api/session 確認後保留登入
  await page.reload();
  await expect(page.getByRole("heading", { name: "總覽" })).toBeVisible();
  await page.goto("/#/tasks");
  await expect(page.locator("table.grid tbody tr").first()).toBeVisible();

  // 新分頁：共用 localStorage 的 token，不必重新登入
  const tab = await page.context().newPage();
  await tab.goto("/");
  await expect(tab.getByRole("heading", { name: "總覽" })).toBeVisible();
  await tab.close();

  await openUserMenu(page);
  await page.getByRole("menuitem", { name: "登出" }).click();
  await expect(page.getByRole("button", { name: "登入" })).toBeVisible();
  expect((await stored()).local[TOKEN_KEY]).toBeUndefined();
  await page.reload();
  await expect(page.getByRole("button", { name: "登入" })).toBeVisible();
  // token 從不出現在 URL
  expect(urls.length).toBeGreaterThan(0);
  expect(urls.filter((u) => u.includes(token))).toEqual([]);
  expect(page.url()).not.toContain(token);
  await expectClean(page, w);
});

test("含 HTML、bidi、零寬字元的任務標題只顯示成文字", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  await page.goto("/#/tasks");
  const cell = page.locator("table.grid tbody tr").filter({ hasText: "onerror" });
  await expect(cell).toHaveCount(1);
  const text = await cell.locator("td").nth(2).innerText();
  expect(text).toBe("<img src=x onerror=alert(1)> �gnp.exe�尾");
  expect(text).not.toMatch(/[\u202a-\u202e\u2066-\u2069\u200b-\u200d\u2060\ufeff]/);
  // 不會產生 <img>，也沒有 alert
  expect(await page.locator("main img, main script").count()).toBe(0);

  await cell.getByRole("link").click();
  const blade = page.getByRole("complementary", { name: "詳細" });
  await expect(blade.locator("pre")).toHaveText("<script>alert(1)</script>\n�evil");
  expect(await page.locator("main img, main script").count()).toBe(0);

  // 總覽與 Agent 卡片也一樣
  await page.goto("/#/agents");
  await expect(page.locator(".acard").filter({ hasText: "auto-1" })).toContainText("<img src=x onerror=alert(1)> �gnp.exe�尾");
  // 主機稽核 widget 預設隱藏：以存在這個瀏覽器的版面打開
  await page.goto("/#/");
  await page.evaluate(() => localStorage.setItem("uran.dashboard", JSON.stringify({ items: [{ id: "audit", size: 4, hide: false }] })));
  await page.reload();
  await expect(page.getByRole("region", { name: "主機稽核" })).toContainText("onerror=alert(1)");
  await page.goto("/#/audit/host");
  await expect(page.locator("table.grid")).toContainText("onerror alert(1)> �gnp.exe�尾");
  // 原文 (展開列)：key=value 照原樣，只是文字
  const first = page.locator("table.grid tbody tr:not(.au-day)").first();
  await first.getByRole("button", { name: "原文" }).click();
  await expect(page.locator("tr.au-raw")).toHaveText("via=web user=uran note=<img src=x onerror=alert(1)> �gnp.exe�尾");
  expect(await page.locator("main img, main script").count()).toBe(0);
  await expectClean(page, w);
});

test("任務：前端檢查、新增、取消", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  await page.goto("/#/tasks");
  await page.getByRole("button", { name: "新增" }).click();
  const dialog = page.getByRole("dialog", { name: "新增任務" });
  await dialog.getByLabel("標題").fill("含\u202e的標題");
  await dialog.getByRole("button", { name: "新增" }).click();
  await expect(dialog.getByRole("alert")).toHaveText("不可包含 bidi 控制字元");

  // 伺服器拒絕：顯示伺服器的錯誤
  await dialog.getByLabel("標題").fill("server-reject");
  await dialog.getByRole("button", { name: "新增" }).click();
  await expect(dialog.getByRole("alert")).toHaveText("rejected by server");

  await dialog.getByLabel("標題").fill("E2E 新任務");
  await dialog.getByLabel("內容").fill("第一行\n第二行");
  await dialog.getByRole("button", { name: "新增" }).click();
  await expect(dialog).toBeHidden();
  const row = page.locator("table.grid tbody tr").filter({ hasText: "E2E 新任務" });
  await expect(row).toHaveCount(1);

  await row.getByRole("checkbox").check();
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "取消" }).click();
  // 先確認 (列出後果)
  const cancelDlg = page.getByRole("dialog", { name: "取消任務" });
  await expect(cancelDlg).toContainText("取消任務 #");
  await cancelDlg.getByRole("button", { name: "取消任務" }).click();
  await expect(row).toHaveCount(0);
  await choose(page, "狀態", "全部");
  await expect(page.locator("table.grid tbody tr").filter({ hasText: "E2E 新任務" })).toContainText("已取消");

  // 失敗原因與重新排入 (詳情面板)
  const failed = page.locator("table.grid tbody tr").filter({ hasText: "失敗的任務" });
  await expect(failed).toContainText("without complete_task");
  await failed.getByRole("link", { name: "失敗的任務" }).click();
  const blade = page.getByRole("complementary", { name: "詳細" });
  await expect(blade.getByRole("region", { name: "失敗原因" })).toContainText("timeout");
  await blade.getByRole("button", { name: "重新排入" }).click();
  await expect(page.getByRole("status")).toContainText("已重新排入任務 #7");
  await expect(failed).toContainText("佇列中");
  await expect(blade.getByRole("button", { name: "重新排入" })).toHaveCount(0);
  // 工具列：取消的任務可以一次選取多個送回
  const cancelled = page.locator("table.grid tbody tr").filter({ hasText: "E2E 新任務" });
  await cancelled.getByRole("checkbox").check();
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "重新排入" }).click();
  await expect(cancelled).toContainText("佇列中");
  await expectClean(page, w);
});

test("核准：卡片 (核准後移到已處理、頂列的待辦數)", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  await page.getByRole("banner").getByRole("link", { name: /^待辦：審核 4/ }).click();
  const card = page.getByRole("article", { name: "改 CI 的 push" });
  await expect(card).toContainText("main · 任務 #12");
  await expect(card).toHaveClass(/ap-high/);
  await expect(card.locator(".ap-left")).toHaveText(/^剩餘 2[34] 小時$/);
  // 拆不出欄位的核准先看全文；關閉不送出
  await card.getByRole("button", { name: "看全文後核准" }).click();
  const dlg = page.getByRole("dialog", { name: "看全文後核准" });
  await expect(dlg).toContainText("推送後可能會跑 CI");
  await expect(dlg).toContainText("allow_failure: true");
  await page.keyboard.press("Escape");
  await expect(card).toBeVisible();
  await card.getByRole("button", { name: "核准" }).click();
  await dlg.getByRole("button", { name: "核准", exact: true }).click();
  await expect(page.getByRole("status")).toContainText(/已核准 #\d+ 改 CI 的 push \(.+\)/);
  await expect(card).toHaveCount(0);
  await expect(page.getByRole("banner").getByRole("link", { name: /^待辦：審核 3/ })).toBeVisible();
  await page.getByRole("button", { name: "已處理" }).click();
  await expect(page.locator(".ap-line").filter({ hasText: "改 CI 的 push" })).toContainText("已核准");
  await expectClean(page, w);
});

test("稽核：來源、關鍵字、分頁", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  await page.goto("/#/audit/host");
  const pager = page.getByRole("navigation", { name: "分頁" });
  const range = page.locator(".foot-range");
  await expect(range).toHaveText("1 - 50 / 250");
  await expect(page.locator("table.grid tbody tr:not(.au-day)")).toHaveCount(50);
  await expect(pager.locator("[aria-current=page]")).toHaveText("1");
  await expect(pager.getByRole("button", { name: /^第 \d+ 頁$/ })).toHaveText(["1", "2", "3", "4", "5"]);
  await expect(pager.getByRole("button", { name: "上一頁" })).toBeDisabled();
  // 伺服器分頁：送出 page 與 size 參數
  const next = page.waitForRequest((r) => /\/api\/audit\/host\?.*\bpage=2&size=50$/.test(r.url()));
  await pager.getByRole("button", { name: "下一頁" }).click();
  await next;
  await expect(range).toHaveText("51 - 100 / 250");
  await expect(pager.locator("[aria-current=page]")).toHaveText("2");
  await pager.getByRole("button", { name: "第 5 頁" }).click();
  await expect(page.locator("table.grid tbody tr:not(.au-day)")).toHaveCount(50);
  await expect(range).toHaveText("201 - 250 / 250");
  await expect(pager.getByRole("button", { name: "下一頁" })).toBeDisabled();
  await pager.getByRole("button", { name: "第 1 頁" }).click();
  await expect(page.locator("table.grid tbody tr:not(.au-day)")).toHaveCount(50);
  // 來源分頁在篩選列
  await page.getByRole("navigation", { name: "稽核" }).getByRole("link", { name: "任務事件" }).click();
  await expect(pager.locator("[aria-current=page]")).toHaveText("1");
  await expect(page.locator("table.grid tbody tr:not(.au-day)").first()).toContainText("task_claimed");
  await page.getByRole("navigation", { name: "稽核" }).getByRole("link", { name: "管理操作" }).click();
  await expect(page).toHaveURL(/#\/audit\/host$/);
  await expect(page.locator("table.grid tbody tr:not(.au-day)").first()).not.toContainText("task_claimed");
  await page.getByLabel("關鍵字").fill("settings_changed");
  await page.getByLabel("關鍵字").press("Enter");
  await expect(range).toHaveText("1 - 50 / 84");
  await expect(pager.getByRole("button", { name: /^第 \d+ 頁$/ })).toHaveText(["1", "2"]);
  await expectClean(page, w);
});

test("底部列：每頁筆數 (20、50、100)、範圍文字、最多 7 個頁碼按鈕、重新整理後保留", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  await page.goto("/#/audit/host");
  const pager = page.getByRole("navigation", { name: "分頁" });
  const range = page.locator(".foot-range");
  const size = page.getByLabel("每頁筆數");
  const rows = page.locator("table.grid tbody tr:not(.au-day)");
  const numbers = pager.getByRole("button", { name: /^第 \d+ 頁$/ });
  // 預設 50；選項 20、50、100；版面為「每頁 [50] 筆」
  await expect(size).toHaveValue("50");
  await expect(size.locator("option")).toHaveText(["20", "50", "100"]);
  await expect(page.locator(".foot-size")).toHaveText(/^每頁\s*20\s*50\s*100\s*筆$/);
  // 換到第 3 頁後改成每頁 20 筆：回到第 1 頁，送出 size=20
  await pager.getByRole("button", { name: "第 3 頁" }).click();
  await expect(range).toHaveText("101 - 150 / 250");
  const req = page.waitForRequest((r) => /\/api\/audit\/host\?.*\bpage=1&size=20$/.test(r.url()));
  await size.selectOption("20");
  await req;
  await expect(range).toHaveText("1 - 20 / 250");
  await expect(rows).toHaveCount(20);
  // 13 頁：最多 7 個位置 (頁碼 + …)，保留首尾與目前頁附近
  await expect(numbers).toHaveText(["1", "2", "3", "4", "5", "13"]);
  await expect(pager.locator(".pg-gap")).toHaveCount(1);
  await pager.getByRole("button", { name: "第 5 頁" }).click();
  await expect(numbers).toHaveText(["1", "4", "5", "6", "13"]);
  await expect(pager.locator(".pg-gap")).toHaveCount(2);
  await expect(range).toHaveText("81 - 100 / 250");
  await pager.getByRole("button", { name: "第 13 頁" }).click();
  await expect(numbers).toHaveText(["1", "9", "10", "11", "12", "13"]);
  await expect(range).toHaveText("241 - 250 / 250");
  await expect(rows).toHaveCount(10);
  expect(await pager.locator("button.pg:not([aria-label$='一頁']), .pg-gap").count()).toBeLessThanOrEqual(7);
  // 存在 localStorage：重新整理 (與其他頁) 後保留
  expect(await page.evaluate(() => localStorage.getItem("uran.pageSize"))).toBe("20");
  await page.reload();
  await expect(size).toHaveValue("20");
  await expect(range).toHaveText("1 - 20 / 250");
  // 每頁 100 筆
  await size.selectOption("100");
  await expect(range).toHaveText("1 - 100 / 250");
  await expect(numbers).toHaveText(["1", "2", "3"]);
  await expect(rows).toHaveCount(100);
  // 前端分頁的清單 (套件 71 筆) 也套用同一個偏好；選取時顯示已選筆數
  await page.goto("/#/settings/packages");
  await expect(size).toHaveValue("100");
  await expect(range).toHaveText("1 - 71 / 71");
  await size.selectOption("20");
  await expect(range).toHaveText("1 - 20 / 71");
  await expect(rows).toHaveCount(20);
  await expect(numbers).toHaveText(["1", "2", "3", "4"]);
  await pager.getByRole("button", { name: "第 4 頁" }).click();
  await expect(range).toHaveText("61 - 71 / 71");
  await expect(page.locator(".foot")).not.toContainText("已選");
  await rows.first().getByRole("checkbox").check();
  await expect(page.locator(".foot-sel")).toHaveText("已選 1 筆");
  // 換筆數時回到第 1 頁
  await size.selectOption("50");
  await expect(range).toHaveText("1 - 50 / 71");
  await expect(pager.locator("[aria-current=page]")).toHaveText("1");
  // 底部列左側為分頁，右側為範圍與每頁筆數
  const left = await pager.boundingBox();
  const right = await page.locator(".foot-size").boundingBox();
  const mid = await range.boundingBox();
  expect(left && right && mid && left.x + left.width < mid.x && mid.x + mid.width < right.x).toBe(true);
  // 不合法的 size：假伺服器 (與 titania 相同) 拒絕
  const token = (await page.evaluate((k) => localStorage.getItem(k), TOKEN_KEY)) ?? "";
  const h = { "Sec-Fetch-Site": "same-origin", "X-Uran-CSRF": token };
  for (const bad of ["0", "19", "101", "%2250%22", "50&size=50", ""]) {
    const r = await page.request.get(`/api/audit?source=host&days=1&q=&page=1&size=${bad}`, { headers: h });
    expect(r.status(), bad).toBe(400);
  }
  expect((await page.request.get("/api/audit?source=host&days=1&q=&page=1", { headers: h })).status()).toBe(400);
  await expectClean(page, w);
});

test("設定：網路與套件白名單", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  await page.goto("/#/settings/network");
  await page.getByRole("button", { name: "新增" }).click();
  const dialog = page.getByRole("dialog", { name: "新增網域" });
  await dialog.getByLabel("網域", { exact: true }).fill("PyPI.org");
  await dialog.getByRole("button", { name: "新增" }).click();
  await expect(dialog.getByRole("alert")).toContainText("小寫");
  await dialog.getByLabel("網域", { exact: true }).fill("host.docker.internal");
  await dialog.getByRole("button", { name: "新增" }).click();
  await expect(dialog.getByRole("alert")).toHaveText("不可使用本機或私有網域");
  await dialog.getByLabel("網域", { exact: true }).fill("blocked.example.com");
  await dialog.getByRole("button", { name: "新增" }).click();
  await expect(dialog.getByRole("alert")).toHaveText("domain rejected");
  await dialog.getByLabel("網域", { exact: true }).fill("pypi.org");
  await dialog.getByLabel("含子網域").check();
  // 含子網域：先確認範圍；取消時不送出
  const posts = (path: string) => requests(page).then((r) => r.filter((x) => x.method === "POST" && x.path === path).length);
  const before = await posts("/api/settings/network");
  await dialog.getByRole("button", { name: "新增" }).click();
  const confirm = page.getByRole("dialog", { name: "確認範圍" });
  await expect(confirm).toContainText("允許 pypi.org 的所有子網域");
  await confirm.getByRole("button", { name: "取消" }).click();
  await expect(confirm).toBeHidden();
  await expect(dialog).toBeVisible();
  expect(await posts("/api/settings/network")).toBe(before);
  // Esc 也是取消
  await dialog.getByRole("button", { name: "新增" }).click();
  await expect(confirm).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(confirm).toBeHidden();
  await expect(dialog).toBeVisible();
  expect(await posts("/api/settings/network")).toBe(before);
  // 確認後才送出
  await dialog.getByRole("button", { name: "新增" }).click();
  await confirm.getByRole("button", { name: "確認新增" }).click();
  await expect(dialog).toBeHidden();
  expect(await posts("/api/settings/network")).toBe(before + 1);
  const row = page.locator("table.grid tbody tr").filter({ hasText: ".pypi.org" });
  await expect(row).toContainText("含子網域");
  await row.getByRole("checkbox").check();
  await page.getByRole("button", { name: "移除" }).click();
  // 先確認 (列出名稱)；取消時不送出
  const removing = page.getByRole("dialog", { name: "移除網域" });
  await expect(removing.locator(".risk-facts")).toContainText(".pypi.org");
  await removing.getByRole("button", { name: "取消" }).click();
  await expect(row).toBeVisible();
  await page.getByRole("button", { name: "移除" }).click();
  await removing.getByRole("button", { name: "移除" }).click();
  await expect(row).toHaveCount(0);
  // 現在不能加入的網域 (舊版加入的) 也能移除：前端不做網域規則檢查，原樣送出
  // 名稱篩選
  await page.getByLabel("篩選名稱").fill("Crates");
  await expect(page.locator("table.grid tbody tr")).toHaveCount(1);
  await expect(page.locator("table.grid tbody tr")).toContainText(".static.crates.io");
  await page.getByLabel("篩選名稱").fill("");
  await expect(page.locator(".foot-range")).toHaveText("共 3 筆");
  const legacy = page.locator("table.grid tbody tr").filter({ hasText: "host.docker.internal" });
  await legacy.getByRole("checkbox").check();
  await page.getByRole("button", { name: "移除" }).click();
  await removing.getByRole("button", { name: "移除" }).click();
  await expect(legacy).toHaveCount(0);

  await page.getByRole("link", { name: "套件白名單" }).click();
  // 分頁：71 筆，每頁 50 筆
  const pager = page.getByRole("navigation", { name: "分頁" });
  const rows = page.locator("table.grid tbody tr");
  await expect(page.locator(".foot-range")).toHaveText("1 - 50 / 71");
  await expect(rows).toHaveCount(50);
  await expect(pager.getByRole("button", { name: /^第 \d+ 頁$/ })).toHaveText(["1", "2"]);
  await pager.getByRole("button", { name: "下一頁" }).click();
  await expect(rows).toHaveCount(21);
  await expect(rows.last()).toContainText("Contoso.Lib6");
  await expect(pager.getByRole("button", { name: "下一頁" })).toBeDisabled();
  // 生態系篩選：回到第 1 頁
  await choose(page, "生態系", "npm");
  await expect(page.locator(".foot-range")).toHaveText("1 - 50 / 56");
  await expect(pager.locator("[aria-current=page]")).toHaveText("1");
  await expect(rows).toHaveCount(50);
  await pager.getByRole("button", { name: "第 2 頁" }).click();
  await expect(rows).toHaveCount(6);
  await choose(page, "生態系", "pypi");
  await expect(page.locator(".foot-range")).toHaveText("共 9 筆");
  await expect(rows).toHaveCount(9);
  await expect(rows.filter({ hasNotText: "pypi" })).toHaveCount(0);
  await choose(page, "生態系", "nuget");
  await expect(rows).toHaveCount(6);
  // 名稱篩選 (不分大小寫) 與生態系同時生效
  const nameFilter = page.getByLabel("篩選名稱");
  await nameFilter.fill("LIB3");
  await expect(rows).toHaveCount(1);
  await expect(rows).toContainText("Contoso.Lib3");
  await choose(page, "生態系", "pypi");
  await expect(rows).toHaveCount(1);
  await expect(rows).toContainText("pylib3");
  await nameFilter.fill("no-such-package");
  await expect(rows).toHaveText(["沒有資料"]);
  await expect(page.locator(".foot-range")).toHaveText("共 0 筆");
  await nameFilter.fill("");
  await choose(page, "生態系", "全部");
  await expect(page.locator(".foot-range")).toHaveText("1 - 50 / 71");
  // 勾選後底部列顯示已選筆數
  await expect(page.locator(".foot")).not.toContainText("已選");
  await rows.filter({ hasText: "pkg-01" }).getByRole("checkbox").check();
  await expect(page.locator(".foot")).toContainText("已選 1 筆");
  await page.getByRole("button", { name: "新增" }).click();
  const pd = page.getByRole("dialog", { name: "新增套件" });
  await choose(pd, "生態系", "pypi");
  await pd.getByLabel("名稱").fill("@scope/x");
  await pd.getByRole("button", { name: "新增" }).click();
  await expect(pd.getByRole("alert")).toBeVisible();
  // 不含 * 的名稱：不需要確認
  const pkgBefore = await posts("/api/settings/packages");
  await pd.getByLabel("名稱").fill("numpy");
  await pd.getByRole("button", { name: "新增" }).click();
  await expect(pd).toBeHidden();
  // 新項目在第 2 頁：以名稱篩選找到
  await nameFilter.fill("numpy");
  await expect(rows).toHaveCount(1);
  await expect(rows.filter({ hasText: "numpy" })).toContainText("pypi");
  await nameFilter.fill("");
  expect(await posts("/api/settings/packages")).toBe(pkgBefore + 1);
  // 含 * 的名稱：先確認，取消時不送出
  await page.getByRole("button", { name: "新增" }).click();
  await choose(pd, "生態系", "npm");
  await pd.getByLabel("名稱").fill("@types/*");
  await pd.getByRole("button", { name: "新增" }).click();
  await expect(confirm).toContainText("允許 npm 中所有符合 @types/* 的套件");
  await confirm.getByRole("button", { name: "取消" }).click();
  await expect(confirm).toBeHidden();
  await expect(pd).toBeVisible();
  expect(await posts("/api/settings/packages")).toBe(pkgBefore + 1);
  await pd.getByRole("button", { name: "新增" }).click();
  await confirm.getByRole("button", { name: "確認新增" }).click();
  await expect(pd).toBeHidden();
  expect(await posts("/api/settings/packages")).toBe(pkgBefore + 2);
  await nameFilter.fill("@types");
  await expect(page.locator("table.grid tbody tr").filter({ hasText: "@types/*" })).toContainText("萬用字元");
  await expect(page.locator(".foot-range")).toHaveText("共 1 筆");
  // 批次移除：勾選的套件一個請求送出 (portia 只重建一次)
  await nameFilter.fill("pylib");
  await expect(rows).toHaveCount(8);
  await rows.filter({ hasText: "pylib1" }).first().getByRole("checkbox").check();
  await rows.filter({ hasText: "pylib2" }).first().getByRole("checkbox").check();
  const removeBefore = await posts("/api/settings/packages/remove");
  const rm = page.waitForRequest((r) => r.url().endsWith("/api/settings/packages/remove"));
  await page.getByRole("button", { name: "移除" }).click();
  const removingPkg = page.getByRole("dialog", { name: "移除套件" });
  await expect(removingPkg.locator(".risk-facts")).toContainText("pylib1");
  await removingPkg.getByRole("button", { name: "移除" }).click();
  const names = ((await rm).postDataJSON() as { packages: { ecosystem: string; name: string }[] }).packages.map((p) => p.name);
  expect(names).toEqual(expect.arrayContaining(["pylib1", "pylib2"]));
  await expect(rows).toHaveCount(6);
  expect(await posts("/api/settings/packages/remove")).toBe(removeBefore + 1);

  await expectClean(page, w);
});

test("版型：沒有麵包屑；標題 → 操作列 → 篩選列 → 表格 (表頭固定、在表格區內捲動) → 底部列", async ({ page }) => {
  const w = await watch(page);
  await page.setViewportSize({ width: 1280, height: 600 });
  await login(page);
  for (const r of ROUTES) {
    await page.goto(`/${r}`);
    await expect(page.locator("main h1")).toHaveCount(1);
    // Agent 與 Environment 在設定裡：位置為「設定 › …」
    if (/^#\/(agents|environments)$/.test(r)) {
      await expect(page.locator(".crumb a")).toHaveText(["設定"]);
      continue;
    }
    await expect(page.locator(".crumb")).toHaveCount(0);
    await expect(page.locator("main")).not.toContainText("›");
  }
  // 總覽：沒有標題列與操作列；上方是固定的頂端列 (狀態、配額、更新時間的按鈕、時間範圍、自訂)
  await page.goto("/#/");
  await expect(page.locator(".title, .cmdbar")).toHaveCount(0);
  await expect(page.locator(".ovtop").getByRole("button", { name: "立即更新" })).toHaveText(/\d{2}:\d{2}/);
  await expect(page.locator(".ovtop").getByRole("button", { name: "自訂" })).toBeVisible();
  const top = await page.locator(".ovtop").boundingBox();
  const firstWidget = await page.locator(".w").first().boundingBox();
  expect(top && firstWidget && firstWidget.y > top.y).toBe(true);

  // 一般頁的順序
  await page.goto("/#/settings/packages");
  await expect(page.locator("table.grid tbody tr")).toHaveCount(50);
  const y = async (sel: string) => (await page.locator(sel).first().boundingBox())?.y ?? -1;
  const order = [await y("main h1"), await y(".side-main .cmdbar"), await y(".side-main .filters"), await y(".side-main .tablewrap"), await y(".side-main .foot")];
  expect([...order].sort((a, b) => a - b)).toEqual(order);
  expect(order.every((v) => v >= 0)).toBe(true);
  // 內層選單在左側
  const sub = await page.getByRole("navigation", { name: "設定" }).boundingBox();
  const bar = await page.locator(".side-main .cmdbar").boundingBox();
  expect(sub && bar && sub.x + sub.width <= bar.x).toBe(true);
  // 底部列貼齊視窗底部；頁面本身不捲動，表格區捲動且表頭固定
  const foot = await page.locator(".foot").boundingBox();
  expect(foot && Math.round(foot.y + foot.height)).toBe(600);
  const wrap = page.locator(".tablewrap");
  expect(await wrap.evaluate((e) => e.scrollHeight > e.clientHeight)).toBe(true);
  const thBefore = await page.locator("table.grid th").nth(1).boundingBox();
  await wrap.evaluate((e) => {
    e.scrollTop = 600;
  });
  await expect.poll(() => wrap.evaluate((e) => e.scrollTop)).toBeGreaterThan(0);
  const thAfter = await page.locator("table.grid th").nth(1).boundingBox();
  expect(thAfter?.y).toBe(thBefore?.y);
  expect(await page.evaluate(() => document.scrollingElement?.scrollTop ?? 0)).toBe(0);
  // 標題旁不放筆數；表格上方也沒有「N 筆」
  await expect(page.locator(".title")).toHaveText("設定");
  await expect(page.locator(".count")).toHaveCount(0);

  // 任務：同樣的順序 (沒有內層選單)
  await page.goto("/#/tasks");
  await expect(page.locator("table.grid tbody tr").first()).toBeVisible();
  const t = [await y("main h1"), await y(".cmdbar"), await y(".filters"), await y(".tablewrap"), await y(".foot")];
  expect([...t].sort((a, b) => a - b)).toEqual(t);
  await expect(page.locator(".foot-range")).toHaveText(/^共 \d+ 筆$/);
  await expectClean(page, w);
});

test("窄螢幕 (< 900px)：篩選列收合、展開後換行，整頁不水平捲動", async ({ page }) => {
  const w = await watch(page);
  await page.setViewportSize({ width: 600, height: 800 });
  await login(page);
  for (const r of ["#/tasks", "#/audit/host", "#/audit/hosts", "#/system", "#/settings/packages", "#/settings/gitlab", "#/settings/secrets", "#/approvals", "#/"]) {
    await page.goto(`/${r}`);
    await expect(page.locator("main h1")).toHaveCount(1);
    await settle(page);
    const over = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    expect(over, r).toBeLessThanOrEqual(0);
    const filters = page.locator(".filters");
    if ((await filters.count()) > 0) {
      const box = await filters.boundingBox();
      const main = await page.locator("main").boundingBox();
      expect(box && main && box.x + box.width <= main.x + main.width + 0.5, r).toBe(true);
    }
  }
  // 稽核的篩選列 (來源、關鍵字、時間) 在窄螢幕收成「篩選」鈕，展開後換成多行
  await page.goto("/#/audit/host");
  const tog = page.locator(".filters").getByRole("button", { name: /^篩選/ });
  await expect(tog).toHaveAttribute("aria-expanded", "false");
  await expect(page.locator(".filters-body")).toBeHidden();
  await tog.click();
  await expect(page.locator(".filters-body")).toBeVisible();
  const heights = await page.locator(".filters-body > *").evaluateAll((els) => els.map((e) => e.getBoundingClientRect().top));
  expect(new Set(heights.map(Math.round)).size).toBeGreaterThan(1);
  await expectClean(page, w);
});

test("圓角：所有可見元件都不是膠囊形或圓形 (狀態圓點、Agent 的頭像、處理中動畫的衛星與 ! / i 圖示除外)", async ({ page }) => {
  const w = await watch(page);
  // 其他測試可能已處理掉待核准：總覽固定回 3 筆待核准，讓導覽的未讀數一定出現
  await page.route("**/api/overview", async (route) => {
    // route.fetch 不會帶瀏覽器加的 Sec-Fetch-Site，明確帶上
    const res = await route.fetch({ headers: { ...(await route.request().allHeaders()), "sec-fetch-site": "same-origin" } });
    if (!res.ok()) return route.fulfill({ response: res });
    const body = (await res.json()) as { status: { approvals_pending: number } };
    body.status.approvals_pending = 3;
    await route.fulfill({ response: res, json: body });
  });
  await login(page);
  /** 回傳圓角達到短邊一半以上 (膠囊或圓形) 的元件 */
  const pills = (includeDots = false) =>
    page.evaluate((includeDots) => {
      const bad: string[] = [];
      const px = (v: string, size: number) => (v.endsWith("%") ? (parseFloat(v) / 100) * size : parseFloat(v) || 0);
      const check = (el: Element, cs: CSSStyleDeclaration, w: number, h: number, label: string) => {
        if (w <= 0 || h <= 0 || cs.display === "none" || cs.visibility === "hidden") return;
        const min = Math.min(w, h);
        for (const corner of [cs.borderTopLeftRadius, cs.borderTopRightRadius, cs.borderBottomRightRadius, cs.borderBottomLeftRadius]) {
          const r = Math.max(...corner.split(" ").map((v, i) => px(v, i === 0 ? w : h)));
          if (r > 0 && (r >= 999 || r * 2 >= min)) {
            bad.push(`${label} ${el.tagName.toLowerCase()}.${[...el.classList].join(".")} r=${corner} ${w}x${h}`);
            return;
          }
        }
      };
      for (const el of document.querySelectorAll("body *")) {
        const r = el.getBoundingClientRect();
        // 狀態圓點 (處理序列的狀態列與卡片)、總覽的 ! / i 圖示 (定案的 demo) 維持正圓
        // Agent 的頭像 (.av) 與天王星旁的衛星 (.orbit-moon) 是圓形
        if ((el.classList.contains("bd-dot") || el.classList.contains("tipb") || el.classList.contains("sev") || el.classList.contains("av") || el.classList.contains("orbit-moon")) && !includeDots) continue;
        check(el, getComputedStyle(el), r.width, r.height, "");
        // 狀態圓點 (.st 的 ::before) 維持正圓
        if (el.classList.contains("st") && !includeDots) continue;
        for (const pseudo of ["::before", "::after"]) {
          const ps = getComputedStyle(el, pseudo);
          if (ps.content === "none" || ps.content === "normal") continue;
          check(el, ps, parseFloat(ps.width) || 0, parseFloat(ps.height) || 0, pseudo);
        }
      }
      return bad;
    }, includeDots);
  for (const r of ROUTES) {
    await page.goto(`/${r}`);
    await settle(page);
    expect(await pills(), r).toEqual([]);
  }
  // 載入中：表格的骨架列與總覽的骨架 widget
  await delay(page, "GET", "/api/tasks", 1500);
  await page.goto("/#/tasks");
  await expect(page.locator("tr.skel-row").first()).toBeVisible();
  expect(await pills()).toEqual([]);
  await delay(page, "GET", "/api/tasks", 0);
  await page.goto("/#/");
  await delay(page, "GET", "/api/overview", 1500);
  await page.reload();
  await expect(page.locator(".w-skel").first()).toBeVisible();
  expect(await pills()).toEqual([]);
  await delay(page, "GET", "/api/overview", 0);
  // 對話框、右側面板、勾選、收合的導覽 (未讀數)
  await page.goto("/#/tasks");
  await page.locator("table.grid tbody tr").first().getByRole("checkbox").check();
  await page.getByRole("link", { name: "整理 roadmap" }).click();
  expect(await pills()).toEqual([]);
  await page.getByRole("button", { name: "新增" }).click();
  await expect(page.getByRole("dialog", { name: "新增任務" })).toBeVisible();
  expect(await pills()).toEqual([]);
  await page.keyboard.press("Escape");
  // 頂列的選單 (使用者、主題)
  await openUserMenu(page);
  expect(await pills()).toEqual([]);
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: /^主題/ }).click();
  await expect(page.getByRole("menuitemradio").first()).toBeVisible();
  expect(await pills()).toEqual([]);
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "收合導覽" }).click();
  await expect(page.locator(".hdr-st.hot")).toBeVisible();
  expect(await pills()).toEqual([]);
  // 共用的圓角變數
  expect(await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--radius").trim())).toBe("6px");
  expect(await page.locator(".hdr-st.hot").evaluate((e) => getComputedStyle(e).borderTopLeftRadius)).toBe("6px");
  expect(await page.locator(".avatar").evaluate((e) => getComputedStyle(e).borderTopLeftRadius)).toBe("6px");
  // 偵測器自我檢查：不排除狀態圓點時會抓到它 (排除的只有圓點與 ! / i 圖示)
  await page.goto("/#/");
  await expect(page.locator(".st").first()).toBeVisible();
  const dots = await pills(true);
  expect(dots.length).toBeGreaterThan(0);
  // 抓到的只有排除的那幾種 (.st 的 ::before、.tipb、.bd-dot、.sev)
  expect(dots.filter((d) => !d.startsWith("::before span.st") && !/^ \w+\.(?:[\w-]+\.)*(?:tipb|bd-dot|sev)(?:\.|\s)/.test(d))).toEqual([]);
  expect(await page.locator(".st").first().evaluate((e) => getComputedStyle(e, "::before").borderTopLeftRadius)).toBe("50%");
  await page.getByRole("button", { name: "展開導覽" }).click();
  await expectClean(page, w);
  // 還在路上的 /api/overview 不留到下一個測試
  await page.unrouteAll({ behavior: "ignoreErrors" });
});

test("深淺主題跟隨系統，頂列固定 #1b2130", async ({ page }) => {
  const w = await watch(page);
  await page.emulateMedia({ colorScheme: "light" });
  await login(page);
  const bg = () => page.evaluate(() => getComputedStyle(document.body).backgroundColor);
  const bar = () => page.locator(".hdr").evaluate((e) => getComputedStyle(e).backgroundColor);
  expect(await bg()).toBe("rgb(255, 255, 255)");
  expect(await bar()).toBe("rgb(27, 33, 48)");
  await page.emulateMedia({ colorScheme: "dark" });
  expect(await bg()).toBe("rgb(20, 25, 35)");
  expect(await bar()).toBe("rgb(27, 33, 48)");
  await expectClean(page, w);
});

test("導覽收合：寬度、hover 顯示名稱、重新整理後保留", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  const nav = page.getByRole("navigation", { name: "主要" });
  expect((await nav.boundingBox())?.width).toBe(248);
  await page.getByRole("button", { name: "收合導覽" }).click();
  expect((await nav.boundingBox())?.width).toBe(52);
  await expect(nav.locator(".nav-label").first()).toBeHidden();
  await nav.getByRole("link", { name: "任務" }).hover();
  await expect(nav.getByRole("link", { name: "任務" }).locator(".nav-label")).toBeVisible();

  await page.reload();
  await expect(page.getByRole("button", { name: "展開導覽" })).toBeVisible();
  expect((await nav.boundingBox())?.width).toBe(52);
  await page.getByRole("button", { name: "展開導覽" }).click();
  expect((await nav.boundingBox())?.width).toBe(248);
  expect(await page.evaluate(() => localStorage.getItem("uran.nav"))).toBe("open");
  await expectClean(page, w);
});

test("偵測器自我檢查：innerHTML 與 style 屬性確實被 CSP 擋下並記錄", async ({ page }) => {
  await watch(page);
  await login(page);
  const blocked = await page.evaluate(() => {
    const el = document.createElement("div");
    document.body.append(el);
    let threw = false;
    try {
      el.innerHTML = "<b>x</b>";
    } catch {
      threw = true;
    }
    el.setAttribute("style", "color: red");
    return { threw, color: getComputedStyle(el).color };
  });
  expect(blocked.threw).toBe(true);
  expect(blocked.color).not.toBe("rgb(255, 0, 0)");
  await expect.poll(() => violations(page)).toEqual(expect.arrayContaining([expect.stringContaining("require-trusted-types-for"), expect.stringContaining("style-src")]));
});

test("token 被竄改或失效 (403)：清掉 token 回登入頁", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  await page.evaluate((k) => localStorage.setItem(k, "0".repeat(64)), TOKEN_KEY);
  await page.reload();
  await expect(page.getByRole("button", { name: "登入" })).toBeVisible();
  expect(await page.evaluate((k) => localStorage.getItem(k), TOKEN_KEY)).toBeNull();
  // 再登入就恢復
  await page.getByLabel("帳號").fill(USER);
  await page.getByLabel("密碼").fill(PASSWORD);
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.getByRole("heading", { name: "總覽" })).toBeVisible();
  expect(await violations(page)).toEqual([]);
  expect(w.console.filter((m) => !/^Failed to load resource: the server responded with a status of 403 /.test(m))).toEqual([]);
  expect(w.errors).toEqual([]);
});

test("cookie 被 localhost 其他 port 的伺服器拿到：只有 cookie 無法使用 API", async ({ page, playwright }) => {
  await login(page);
  const token = (await page.evaluate((k) => localStorage.getItem(k), TOKEN_KEY)) ?? "";
  expect(token).toMatch(/^[0-9a-f]{64}$/);

  // cookie 不分 port：瀏覽器把 WebUI 的 cookie 也送給 localhost 的其他伺服器 (例如 agent 寫的 dev server)
  await page.goto(`${OTHER}/dev`);
  await expect(page.locator("p")).toHaveText("other local server");
  const req = await playwright.request.newContext();
  const recorded = (await (await req.get(`${OTHER}/__recorded`)).json()) as { url: string; cookie: string | null }[];
  const cookie = recorded.find((r) => r.url === "/dev")?.cookie ?? "";
  expect(cookie).toMatch(/uran-e2e=[0-9a-f]{64}/);
  // token 只在 WebUI origin 的 localStorage，其他伺服器拿不到
  expect(JSON.stringify(recorded)).not.toContain(token);

  // 拿到的 cookie (加上偽造的 Sec-Fetch-Site、Origin) 呼叫 API：一律 403，回應不含 token
  const forged = { Cookie: cookie, "Sec-Fetch-Site": "same-origin", Origin: BASE, "Content-Type": "application/json" };
  const calls: [string, string][] = [
    ["GET", "/api/session"],
    ["GET", "/api/overview"],
    ["GET", "/api/tasks?status=all&q=&agent="],
    ["GET", "/api/settings/network"],
    ["GET", "/api/settings/secrets"],
    ["POST", "/api/tasks"],
    ["POST", "/api/approvals/3/approve"],
    ["POST", "/api/settings/network/remove"],
    ["GET", "/api/settings/config"],
    ["GET", "/api/pending"],
    ["POST", "/api/settings/config"],
    ["POST", "/api/settings/config/cancel"],
    ["POST", "/api/settings/secrets"],
    ["POST", "/api/logout"],
  ];
  for (const [method, path] of calls) {
    const r = await req.fetch(`${BASE}${path}`, { method, headers: forged, data: method === "POST" ? "{}" : undefined });
    expect(r.status(), `${method} ${path}`).toBe(403);
    const body = await r.text();
    expect(body).not.toContain(token);
    expect(body).not.toMatch(/[0-9a-f]{64}/);
  }
  // 對照：同一個 cookie 加上 token 才能用 (上面的拒絕沒有登出這個 session)
  const ok = await req.get(`${BASE}/api/session`, { headers: { ...forged, "X-Uran-CSRF": token } });
  expect(ok.status()).toBe(200);
  expect(await ok.json()).toEqual({ user: USER });
  await req.dispose();
});

test("即時更新：每個分頁一條串流 (帶 X-Uran-Poll: 1)，不再輪詢；使用者操作不帶；只有串流時 30 分鐘後回登入頁", async ({ page }) => {
  const w = await watch(page);
  await page.clock.install();
  // 之前的測試留下的請求不算
  await requests(page, true);
  await login(page);
  await expect(page.getByRole("heading", { name: "總覽" })).toBeVisible();
  // 登入後第一次載入是使用者操作
  await expect.poll(async () => (await requests(page)).some((r) => r.path === "/api/overview")).toBe(true);
  const first = (await requests(page)).filter((r) => r.path === "/api/overview");
  expect(first.every((r) => r.poll === false)).toBe(true);
  // 之後的更新只經一條串流 (POST、帶 X-Uran-Poll)：不再定時 GET
  // 總覽讀到後 widget 才加上自己的訂閱而重新連線：等訂閱齊了，同時仍只有一條
  const streams = async () => (await (await page.request.get("/__e2e/streams")).json()) as { open: number; last: string[] };
  await expect
    .poll(async () => {
      await page.clock.runFor(100);
      return (await streams()).last.some((t) => t.startsWith("/api/logs?"));
    })
    .toBe(true);
  await expect.poll(async () => (await streams()).open).toBe(1);
  expect((await requests(page)).filter((r) => r.path === "/api/stream").every((r) => r.method === "POST" && r.poll === true)).toBe(true);
  await requests(page, true);
  await page.clock.runFor(30_000);
  expect((await requests(page)).filter((r) => r.method === "GET")).toEqual([]);
  // 使用者按「重新整理」(Agent 頁) 不帶；換頁時訂閱改變，重新連線一次
  await page.goto("/#/agents");
  await expect(page.getByRole("heading", { name: "管理 Agent" })).toBeVisible();
  await page.clock.runFor(100);
  await requests(page, true);
  await page.getByRole("button", { name: "重新整理" }).click();
  await expect.poll(async () => (await requests(page)).filter((r) => r.path === "/api/agents").length).toBeGreaterThan(0);
  expect((await requests(page)).filter((r) => r.path === "/api/agents").every((r) => r.poll === false)).toBe(true);

  // 20 分鐘後有使用者操作 (換頁)：延長
  await page.request.get("/__e2e/advance?ms=" + 20 * 60_000);
  await page.goto("/#/tasks");
  await expect(page.getByRole("heading", { name: "任務" })).toBeVisible();
  await expect.poll(async () => (await requests(page)).some((r) => r.path === "/api/tasks" && r.poll === false)).toBe(true);
  await page.clock.runFor(100);
  // 再 29 分鐘 (登入後 49 分鐘)：只有串流，仍然有效
  await page.request.get("/__e2e/advance?ms=" + 29 * 60_000);
  await page.clock.runFor(2_000);
  await page.waitForTimeout(1_500);
  await expect(page.getByRole("navigation", { name: "主要" })).toBeVisible();
  // 再 1 分鐘：最後一次使用者操作後滿 30 分鐘，伺服器結束串流；重新連線收到 401，回登入頁
  await page.request.get("/__e2e/advance?ms=" + 60_000);
  await expect
    .poll(
      async () => {
        await page.clock.runFor(1_000);
        return page.getByRole("button", { name: "登入" }).isVisible();
      },
      { timeout: 15_000 },
    )
    .toBe(true);
  expect(await violations(page)).toEqual([]);
  expect(w.console.filter((m) => !/^Failed to load resource: the server responded with a status of 401 /.test(m))).toEqual([]);
  expect(w.errors).toEqual([]);
});

test("假伺服器的 X-Uran-Poll：只接受正好一個 1", async ({ page }) => {
  await login(page);
  const token = (await page.evaluate((k) => localStorage.getItem(k), TOKEN_KEY)) ?? "";
  const h = { "Sec-Fetch-Site": "same-origin", "X-Uran-CSRF": token };
  expect((await page.request.get("/api/session", { headers: { ...h, "X-Uran-Poll": "1" } })).status()).toBe(200);
  for (const v of ["0", "true", "01", ""]) {
    expect((await page.request.get("/api/session", { headers: { ...h, "X-Uran-Poll": v } })).status(), v).toBe(400);
  }
});

test("主題切換：系統、淺色、深色；data-theme、重新整理後保留、初次載入不閃爍", async ({ page }) => {
  const w = await watch(page);
  // 記錄 <html data-theme> 設定與 #root 第一次有內容的先後 (初次載入不閃爍：主題先於畫面)
  await page.addInitScript(() => {
    const log: string[] = [];
    (window as unknown as { __order: string[] }).__order = log;
    new MutationObserver((ms) => {
      for (const m of ms) {
        if (m.type === "attributes" && m.attributeName === "data-theme") log.push(`theme:${document.documentElement.getAttribute("data-theme")}`);
        if (m.type === "childList" && (m.target as Element).id === "root" && !log.includes("root")) log.push("root");
      }
    }).observe(document, { attributes: true, childList: true, subtree: true });
  });
  await page.emulateMedia({ colorScheme: "light" });
  await login(page);
  const bg = () => page.evaluate(() => getComputedStyle(document.body).backgroundColor);
  const attr = () => page.evaluate(() => document.documentElement.getAttribute("data-theme"));
  const scheme = () => page.evaluate(() => getComputedStyle(document.documentElement).colorScheme);
  const themeBtn = page.getByRole("button", { name: /^主題/ });
  const pick = async (label: string) => {
    await themeBtn.click();
    await page.getByRole("menuitemradio", { name: label }).click();
    await expect(page.getByRole("menu")).toHaveCount(0);
  };
  // 預設：系統 (沒有 data-theme)，跟隨 prefers-color-scheme
  await expect(themeBtn).toHaveAccessibleName("主題");
  await themeBtn.click();
  await expect(page.getByRole("menuitemradio")).toHaveText(["淺色", "深色", "系統"]);
  await expect(page.getByRole("menuitemradio", { name: "系統" })).toHaveAttribute("aria-checked", "true");
  await page.keyboard.press("Escape");
  expect(await attr()).toBeNull();
  expect(await bg()).toBe("rgb(255, 255, 255)");
  // 深色：覆寫系統的淺色
  await pick("深色");
  expect(await attr()).toBe("dark");
  expect(await bg()).toBe("rgb(20, 25, 35)");
  expect(await scheme()).toBe("dark");
  await themeBtn.click();
  await expect(page.getByRole("menuitemradio", { name: "深色" })).toHaveAttribute("aria-checked", "true");
  await page.keyboard.press("Escape");
  expect(await page.evaluate(() => localStorage.getItem("uran.theme"))).toBe("dark");
  // 重新整理後保留，且在畫面出現前就已設定
  await page.reload();
  await expect(page.getByRole("heading", { name: "總覽" })).toBeAttached();
  expect(await attr()).toBe("dark");
  expect(await bg()).toBe("rgb(20, 25, 35)");
  const order = await page.evaluate(() => (window as unknown as { __order: string[] }).__order);
  expect(order.indexOf("theme:dark")).toBeGreaterThanOrEqual(0);
  expect(order.indexOf("theme:dark")).toBeLessThan(order.indexOf("root"));
  // 淺色：覆寫系統的深色
  await page.emulateMedia({ colorScheme: "dark" });
  await pick("淺色");
  expect(await attr()).toBe("light");
  expect(await bg()).toBe("rgb(255, 255, 255)");
  expect(await scheme()).toBe("light");
  // 系統：移除 data-theme，跟隨系統 (目前深色)，系統改變時跟著變
  await pick("系統");
  expect(await attr()).toBeNull();
  expect(await bg()).toBe("rgb(20, 25, 35)");
  await page.emulateMedia({ colorScheme: "light" });
  expect(await bg()).toBe("rgb(255, 255, 255)");
  expect(await page.evaluate(() => localStorage.getItem("uran.theme"))).toBe("system");
  // 頂列兩種主題都固定
  expect(await page.locator(".hdr").evaluate((e) => getComputedStyle(e).backgroundColor)).toBe("rgb(27, 33, 48)");
  // 鍵盤：開啟時焦點在已勾選的項目，↓ 移動，Enter 選擇，Esc 關閉並回到按鈕
  await themeBtn.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("menuitemradio", { name: "系統" })).toBeFocused();
  await expect(page.getByRole("menuitemradio", { name: "系統" })).toHaveAttribute("aria-checked", "true");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await expect(page.getByRole("menuitemradio", { name: "深色" })).toBeFocused();
  await page.keyboard.press("Enter");
  expect(await attr()).toBe("dark");
  await expect(themeBtn).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("menu")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toHaveCount(0);
  await expect(themeBtn).toBeFocused();
  // localStorage 無法使用 (被封鎖)：不出錯，用系統
  await page.evaluate(() => {
    Object.defineProperty(window, "localStorage", {
      get() {
        throw new DOMException("blocked", "SecurityError");
      },
    });
  });
  await pick("淺色");
  expect(await attr()).toBe("light");
  await expectClean(page, w);
});

test("User 選單：開關、Esc、點外面關閉、登出", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  // 之前的測試留下的請求不算
  await requests(page, true);
  const btn = page.getByRole("button", { name: "使用者選單" });
  const menu = page.getByRole("menu", { name: "使用者選單" });
  // 頂列右上：只有頭像 (名稱在 title 與選單內)；沒有直接的登出按鈕
  await expect(btn).toHaveText("U");
  await expect(btn).toHaveAttribute("title", USER);
  await expect(btn.locator(".avatar")).toHaveText("U");
  await expect(page.getByRole("button", { name: "登出" })).toHaveCount(0);
  await expect(btn).toHaveAttribute("aria-expanded", "false");
  const box = await btn.boundingBox();
  const hdr = await page.locator(".hdr").boundingBox();
  expect(box && hdr && box.x + box.width > hdr.width - 40).toBe(true);
  // 點擊開啟：帳號名稱與登出；焦點在第一個項目
  await btn.click();
  await expect(menu).toBeVisible();
  await expect(btn).toHaveAttribute("aria-expanded", "true");
  await expect(menu.locator(".menu-user")).toHaveText(USER);
  await expect(menu.getByRole("menuitem", { name: "稽核紀錄" })).toBeFocused();
  await expect(menu.getByRole("menuitem")).toHaveText(["稽核紀錄", "用量分析", "系統", "設定", "登出"]);
  // Esc：關閉並回到按鈕
  await page.keyboard.press("Escape");
  await expect(menu).toHaveCount(0);
  await expect(btn).toBeFocused();
  // 再點一次按鈕：開、關
  await btn.click();
  await expect(menu).toBeVisible();
  await btn.click();
  await expect(menu).toHaveCount(0);
  // 點外面關閉
  await btn.click();
  await expect(menu).toBeVisible();
  // 點空白處 (卡片的計時條，不會碰到按鈕或連結；選單在右上角，不會蓋住)
  await page.locator("main article .bd-tk-bar").first().click();
  await expect(menu).toHaveCount(0);
  // 鍵盤開啟 (Enter)，Tab 離開時關閉
  await btn.focus();
  await page.keyboard.press("Enter");
  await expect(menu.getByRole("menuitem", { name: "稽核紀錄" })).toBeFocused();
  await expect(menu.getByRole("menuitem")).toHaveText(["稽核紀錄", "用量分析", "系統", "設定", "登出"]);
  await page.keyboard.press("Tab");
  await expect(menu).toHaveCount(0);
  // 登出 (送出中顯示轉圈並停用)
  await delay(page, "POST", "/api/logout", 800);
  await btn.click();
  const out = menu.getByRole("menuitem", { name: "登出" });
  await out.click();
  await expect(out).toHaveAttribute("aria-busy", "true");
  await expect(out).toBeDisabled();
  await expect(out.locator("svg.spin")).toBeVisible();
  await expect(page.getByRole("button", { name: "登入" })).toBeVisible();
  expect((await requests(page)).filter((r) => r.path === "/api/logout").length).toBe(1);
  await expectClean(page, w);
});

test("按鈕 loading：送出中顯示轉圈並停用，不重複送出", async ({ page }) => {
  const w = await watch(page);
  // 登入
  await delay(page, "POST", "/api/login", 800);
  await page.goto("/");
  await page.getByLabel("帳號").fill(USER);
  await page.getByLabel("密碼").fill(PASSWORD);
  await requests(page, true);
  const loginBtn = page.getByRole("button", { name: "登入" });
  await loginBtn.click();
  await expect(loginBtn).toBeDisabled();
  await expect(loginBtn).toHaveAttribute("aria-busy", "true");
  await expect(loginBtn.locator("svg.spin")).toBeVisible();
  // 送出中再送一次 (例如 Enter)：被忽略
  await page.evaluate(() => document.querySelector("form")?.requestSubmit());
  await expect(page.getByRole("navigation", { name: "主要" })).toBeVisible();
  expect((await requests(page)).filter((r) => r.path === "/api/login").length).toBe(1);

  // 新增任務
  await page.goto("/#/tasks");
  await delay(page, "POST", "/api/tasks", 800);
  await page.getByRole("button", { name: "新增" }).click();
  const dialog = page.getByRole("dialog", { name: "新增任務" });
  await dialog.getByLabel("標題").fill("loading 測試");
  await requests(page, true);
  const add = dialog.getByRole("button", { name: "新增" });
  await add.click();
  await expect(add).toBeDisabled();
  await expect(add).toHaveAttribute("aria-busy", "true");
  await expect(add.locator("svg.spin")).toBeVisible();
  await add.click({ force: true }).catch(() => undefined);
  await page.evaluate(() => {
    const f = document.querySelector("dialog form") as HTMLFormElement | null;
    f?.requestSubmit();
    f?.requestSubmit();
  });
  await expect(dialog).toBeHidden();
  expect((await requests(page)).filter((r) => r.method === "POST" && r.path === "/api/tasks").length).toBe(1);
  const row = page.locator("table.grid tbody tr").filter({ hasText: "loading 測試" });
  await expect(row).toHaveCount(1);

  // 取消任務 (操作列)
  const id = Number(await row.locator("td").nth(1).innerText());
  await delay(page, "POST", `/api/tasks/${id}/cancel`, 800);
  await row.getByRole("checkbox").check();
  await requests(page, true);
  const cancel = page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "取消" });
  await cancel.click();
  await page.getByRole("dialog", { name: "取消任務" }).getByRole("button", { name: "取消任務" }).click();
  await expect(cancel).toHaveAttribute("aria-busy", "true");
  await expect(cancel).toBeDisabled();
  await expect(cancel.locator("svg.spin")).toBeVisible();
  await expect(row).toHaveCount(0);
  expect((await requests(page)).filter((r) => r.method === "POST" && r.path === `/api/tasks/${id}/cancel`).length).toBe(1);
  await expectClean(page, w);
});

test("核准與拒絕：送出中只有按下的按鈕轉圈，兩個都停用", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  // 其他測試可能已處理掉待核准：清單與核准的回應改由測試提供 (核准延遲 800ms)
  const pending = {
    id: 77,
    action: "部署 staging",
    agent: "main",
    task_id: 12,
    summary: "main asks: 可以部署嗎？",
    status: "pending",
    created: new Date().toISOString(),
    expires: new Date(Date.now() + 3600_000).toISOString(),
  };
  await page.route(
    (u) => u.pathname === "/api/approvals",
    (route) => route.fulfill({ json: [pending] }),
  );
  // 即時更新會推送 mock server 的清單 (沒有這筆)：這個測試不連串流
  await page.route(
    (u) => u.pathname === "/api/stream",
    (route) => route.fulfill({ status: 200, contentType: "text/event-stream", body: "" }),
  );
  let posts = 0;
  await page.route(
    (u) => u.pathname === "/api/approvals/77/approve",
    async (route) => {
      posts++;
      await new Promise((r) => setTimeout(r, 800));
      await route.fulfill({ json: {} });
    },
  );
  await page.goto("/#/approvals");
  const card = page.getByRole("article", { name: "部署 staging" });
  const approve = card.getByRole("button", { name: "核准" });
  const deny = card.getByRole("button", { name: "拒絕" });
  await approve.click();
  await expect(approve).toHaveAttribute("aria-busy", "true");
  await expect(approve.locator("svg.spin")).toBeVisible();
  await expect(approve).toBeDisabled();
  await expect(deny).toBeDisabled();
  await expect(deny.locator("svg.spin")).toHaveCount(0);
  // 送出中再按：不重複送出
  await approve.click({ force: true }).catch(() => undefined);
  await deny.click({ force: true }).catch(() => undefined);
  await expect(approve).not.toHaveAttribute("aria-busy", "true");
  await expect(approve).toBeEnabled();
  expect(posts).toBe(1);
  await expectClean(page, w);
});

test("載入中：資料到達前顯示骨架；重新整理時保留舊資料並顯示細的進度條", async ({ page }) => {
  const w = await watch(page);
  // 總覽的 widget 骨架
  await delay(page, "GET", "/api/overview", 1500);
  await login(page);
  await expect(page.locator(".w-skel").first()).toBeVisible();
  expect(await page.locator(".w-skel").count()).toBe(5);
  await expect(page.locator(".wg[aria-busy=true]")).toBeAttached();
  await expect(page.locator(".toprog.on")).toBeAttached();
  await expect(page.locator(".w-skel")).toHaveCount(0, { timeout: 5000 });
  await expect(page.getByRole("region", { name: "處理序列" })).toBeVisible();
  await delay(page, "GET", "/api/overview", 0);

  // 表格的骨架列
  await delay(page, "GET", "/api/tasks", 1200);
  await page.goto("/#/tasks");
  await expect(page.locator("table.grid tbody tr.skel-row").first()).toBeVisible();
  await expect(page.locator("table.grid tbody")).toContainText("載入中");
  await expect(page.locator("table.grid tbody tr.skel-row")).toHaveCount(0, { timeout: 5000 });
  const firstRow = page.locator("table.grid tbody tr:not(.au-day)").first();
  await expect(firstRow).toContainText(/\S/);
  const before = await page.locator("table.grid tbody tr:not(.au-day)").count();
  // 重新整理：不閃爍 (保留舊資料、沒有骨架)，頂列下緣有進度條
  await page.getByRole("button", { name: "重新整理" }).click();
  await expect(page.locator(".toprog.on")).toBeAttached();
  expect(await page.locator("table.grid tbody tr.skel-row").count()).toBe(0);
  expect(await page.locator("table.grid tbody tr:not(.au-day)").count()).toBe(before);
  await expect(page.locator(".toprog.on")).toHaveCount(0, { timeout: 5000 });

  // 稽核換頁：保留目前頁到新資料到達
  await delay(page, "GET", "/api/tasks", 0);
  await page.goto("/#/audit/host");
  await expect(page.locator(".foot-range")).toHaveText("1 - 50 / 250");
  await delay(page, "GET", "/api/audit/host", 1000);
  await page.getByRole("navigation", { name: "分頁" }).getByRole("button", { name: "第 2 頁" }).click();
  expect(await page.locator("table.grid tbody tr.skel-row").count()).toBe(0);
  await expect(page.locator("table.grid tbody tr:not(.au-day)")).toHaveCount(50);
  await expect(page.locator("table.grid tbody tr:not(.au-day)").first()).toContainText("備註");
  await expect(page.locator("table.grid tbody tr:not(.au-day)").first()).not.toContainText("備註", { timeout: 5000 });
  await expectClean(page, w);
});

test("hover 與 active 有視覺回饋 (按鈕、分頁、操作列、頂列)", async ({ page }) => {
  const w = await watch(page);
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  await login(page);
  await page.goto("/#/audit/host");
  await expect(page.locator(".foot-range")).toHaveText("1 - 50 / 250");
  const bgOf = (sel: string) => page.locator(sel).first().evaluate((e) => getComputedStyle(e).backgroundColor);
  for (const sel of [".pager .pg:not(.on):not(:disabled)", ".cmdbar .cmd", ".hdr-user", ".hdr .hdr-btn", ".subtabs a:not(.on)"]) {
    await page.mouse.move(0, 0);
    const base = await bgOf(sel);
    await page.locator(sel).first().hover();
    await expect.poll(() => bgOf(sel), sel).not.toBe(base);
  }
  // 主要按鈕 (登入以外)：新增任務對話框
  await page.goto("/#/tasks");
  await page.getByRole("button", { name: "新增" }).click();
  const pri = page.getByRole("dialog", { name: "新增任務" }).locator(".btn.pri");
  const base = await pri.evaluate((e) => getComputedStyle(e).backgroundColor);
  await pri.hover();
  await expect.poll(() => pri.evaluate((e) => getComputedStyle(e).backgroundColor)).not.toBe(base);
  // 過渡設定 (transition) 存在
  expect(await pri.evaluate((e) => getComputedStyle(e).transitionProperty)).toContain("background-color");
  await page.keyboard.press("Escape");
  await expectClean(page, w);
});

test("設定表單：分頁、唯讀、修改才可儲存、送出中轉圈、儲存後重新讀取、復原、錯誤", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  await openUserPage(page, "設定");
  // 預設為一般
  await expect(page).toHaveURL(/#\/settings\/general$/);
  const sub = page.getByRole("navigation", { name: "設定" });
  await expect(sub.getByRole("link")).toHaveText(["一般", "功能", "工作模式", "任務佇列", "Agent 共用設定", "GitLab", "MR、Issue", "Push 與留言", "權限", "內建規則", "內容掃描", "WebUI", "主機連線", "網路白名單", "套件白名單", "私有 registry", "管理 Agent", "管理環境", "Secret", "Claude", "維護", "自動清理", "版本"]);
  await expect(sub.getByRole("link", { name: "一般" })).toHaveAttribute("aria-current", "page");
  // 不提 CLI 指令、設定鍵與級別
  await expect(page.locator("main")).not.toContainText(/uran (?=[a-z])/);
  await expect(page.locator("main")).not.toContainText("agent.memory");

  await sub.getByRole("link", { name: "Agent 共用設定", exact: true }).click();
  const save = page.locator(".savebar").getByRole("button", { name: "儲存" });
  const reset = page.locator(".savebar").getByRole("button", { name: "復原" });
  const memory = page.getByLabel("記憶體", { exact: true });
  await expect(memory).toHaveValue("8g");
  await expect(save).toBeDisabled();
  await expect(reset).toBeDisabled();
  // 唯讀的鍵：純文字 (不是停用的輸入框)
  await expect(page.getByLabel("額外 Ubuntu 套件")).toHaveCount(0);
  await expect(page.locator(".frow").filter({ hasText: "額外 Ubuntu 套件" }).locator(".frow-t")).toBeVisible();
  // 沒有修改時不顯示變更數
  await expect(page.locator(".savebar-n")).toHaveText("");
  // 改回原值：不算修改
  await memory.fill("16g");
  await expect(save).toBeEnabled();
  await expect(page.locator(".savebar-n")).toHaveText("1 項變更");
  // 輸入中就檢查格式 (不必等儲存)
  await memory.fill("16");
  await expect(page.locator(".frow").filter({ hasText: "記憶體" }).getByRole("alert")).toHaveText("數字加單位 (k、m、g)，至少 512m，例如 8g");
  await memory.fill("8g");
  await expect(save).toBeDisabled();
  // 復原
  await memory.fill("16g");
  await reset.click();
  await expect(memory).toHaveValue("8g");
  await expect(save).toBeDisabled();
  // 前端檢查：不送出
  const posts = () => requests(page).then((r) => r.filter((x) => x.method === "POST" && x.path === "/api/settings/config").length);
  const before = await posts();
  await page.getByLabel("Image 過舊提醒 (天)").fill("7.5");
  await save.click();
  await expect(page.locator(".frow-e")).toHaveText("需為 0 以上的整數");
  expect(await posts()).toBe(before);
  await page.getByLabel("Image 過舊提醒 (天)").fill("14");
  // 開關
  const tel = page.getByRole("switch", { name: "傳送使用統計" });
  await expect(tel).toHaveAttribute("aria-checked", "false");
  await tel.click();
  await expect(tel).toHaveAttribute("aria-checked", "true");
  await memory.fill("16g");
  // 送出中：轉圈並停用
  await delay(page, "POST", "/api/settings/config", 800);
  await save.click();
  await expect(save).toHaveAttribute("aria-busy", "true");
  await expect(save.locator("svg.spin")).toBeVisible();
  await expect(save).toBeDisabled();
  await expect(reset).toBeDisabled();
  // 儲存後重新讀取：沒有修改
  await expect(save).not.toHaveAttribute("aria-busy", "true");
  await expect(save).toBeDisabled();
  await expect(memory).toHaveValue("16g");
  await expect(page.getByLabel("Image 過舊提醒 (天)")).toHaveValue("14");
  await expect(tel).toHaveAttribute("aria-checked", "true");
  expect(await posts()).toBe(before + 1);
  await page.reload();
  await expect(page.getByLabel("記憶體", { exact: true })).toHaveValue("16g");
  // 伺服器拒絕：顯示錯誤、保留輸入
  await page.getByLabel("CPU", { exact: true }).fill("999");
  await save.click();
  await expect(page.getByRole("alert")).toContainText("agent.cpus: at most 64");
  await expect(page.getByLabel("CPU", { exact: true })).toHaveValue("999");
  await reset.click();
  // 上面刻意觸發的 409
  w.console = w.console.filter((m) => !m.includes("status of 409"));
  // 離開不詢問
  await sub.getByRole("link", { name: "GitLab" }).click();
  await expect(page.getByRole("region", { name: "範圍", exact: true })).toBeVisible();
  await expect(page.getByRole("region", { name: "範圍", exact: true }).getByLabel("觸發者", { exact: true })).toHaveCount(0);
  // 清單 (觸發者在任務佇列)
  await sub.getByRole("link", { name: "任務佇列" }).click();
  const trusted = page.getByLabel("觸發者", { exact: true });
  // 清單：多行輸入框 (一行一項；也接受空白或逗號分隔)
  await expect(trusted).toHaveValue("alice\nbob");
  expect(await trusted.evaluate((e) => e.tagName)).toBe("TEXTAREA");
  await trusted.fill("alice bob carol");
  await page.locator(".savebar").getByRole("button", { name: "儲存" }).click();
  // 儲存成功：GitLab 的設定由 core daemon 啟動時讀入，提示套用 (收緊的立即生效)
  await expect(page.getByRole("status")).toHaveText("已儲存；收緊的立即生效，其他套用後生效");
  await expect(page.getByRole("region", { name: "套用設定" })).toContainText("有設定還沒套用");
  await expect(trusted).toHaveValue("alice\nbob\ncarol");
  // 待辦也列出 (core 比對執行中的 daemon 讀入的設定)；「套用」到系統頁
  const back = page.url();
  await page.goto("/#/approvals?show=notice");
  const startRow = page.getByRole("region", { name: "通知", exact: true }).locator("li", { hasText: "有設定還沒套用" });
  await expect(startRow).toBeVisible();
  await expect(startRow.getByRole("link", { name: "套用" })).toHaveAttribute("href", "#/system");
  await page.goto(back);

  // WebUI：存取設定唯讀，登入的時間可改；密碼只顯示時間
  await sub.getByRole("link", { name: "WebUI" }).click();
  await expect(page.locator(".frow", { has: page.getByText("Port", { exact: true }) }).locator(".frow-t")).toHaveText("1781");
  await expect(page.locator(".frow", { hasText: "帳號" }).first().locator("input")).toHaveCount(0);
  await expect(page.getByRole("switch", { name: "啟用" })).toBeDisabled();
  await expect(page.locator(".frow", { hasText: "密碼" }).first().locator(".frow-t")).toHaveText(/^最後變更 \d{4}-\d{2}-\d{2} \d{2}:\d{2}$/);
  // HTTPS 轉送的 port 可以改；太小的在輸入時就說明
  const dev = page.getByLabel("HTTPS 轉送的 port");
  await expect(dev).toHaveValue("1782");
  await dev.fill("80");
  await expect(page.locator(".frow", { has: dev }).getByRole("alert")).toHaveText("1024 到 65535");
  await dev.fill("1790");
  await page.locator(".savebar").getByRole("button", { name: "儲存" }).click();
  await expect(page.getByRole("status")).toHaveText("已儲存");
  await expect(dev).toHaveValue("1790");
  // 其他的寫出指令與後果
  const user = page.locator(".frow", { has: page.getByText("帳號", { exact: true }) }).first();
  await user.getByRole("button", { name: "編輯指引" }).click();
  await expect(user.locator("code")).toHaveText(["uran config set web.user uran", "uran start"]);
  await expect(page.locator(".frow", { has: page.getByText("憑證", { exact: true }) })).toContainText("自備，2027-06-01 到期");
  const idle = page.getByLabel("閒置登出 (分鐘)");
  await expect(idle).toBeEnabled();
  await expect(idle).toHaveValue("30");
  await idle.fill("60");
  await page.locator(".savebar").getByRole("button", { name: "儲存" }).click();
  // 套用後才生效：橫幅提示
  await expect(page.getByRole("status")).toHaveText("已儲存；套用後才會生效");
  await expect(page.getByRole("region", { name: "套用設定" })).toContainText("有設定還沒套用");
  await expect(idle).toHaveValue("60");
  await expectClean(page, w);
});

test("設定：待追認的鍵存成提案，可取消", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  await page.goto("/#/settings/general");
  const ws = page.locator(".frow", { hasText: "Workspace" });
  // 既有的提案：ⓘ 顯示提議的值與套用方式 (uran confirm)
  await expect(ws.locator(".pend")).toHaveText("要確認");
  await expect(ws.locator(".pend").getByRole("img")).toHaveAttribute("aria-label", "提議的值：/Volumes/Data/uran-workspace。確認後才套用 (輸入框是目前的值)");
  await expect(ws.getByRole("textbox")).toHaveValue("/home/uran/uran-workspace");
  await ws.getByRole("button", { name: "取消" }).click();
  await expect(ws.locator(".pend")).toHaveCount(0);
  // 再提一次：輸入框仍是目前的值 (等 uran confirm 才套用)，ⓘ 是提議的值
  await ws.getByRole("textbox").fill("/Volumes/Work");
  await page.locator(".savebar").getByRole("button", { name: "儲存" }).click();
  await expect(ws.locator(".pend").getByRole("img")).toHaveAttribute("aria-label", /^提議的值：\/Volumes\/Work。/);
  await expect(ws.getByRole("textbox")).toHaveValue("/home/uran/uran-workspace");
  await expect(page.locator(".savebar").getByRole("button", { name: "儲存" })).toBeDisabled();
  await expectClean(page, w);
});

test("下拉：與輸入框同寬同邊框、浮動卡片、勾號、鍵盤 (上下、Enter、Esc)、點外面關閉", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  await page.goto("/#/settings/general");
  const combo = page.getByRole("combobox", { name: "容器引擎" });
  const list = page.getByRole("listbox", { name: "容器引擎" });
  await expect(combo).toHaveText("auto");
  await expect(combo).toHaveAttribute("aria-expanded", "false");
  // 外觀與 Workspace 的輸入框相同
  const ws = page.locator(".frow", { hasText: "Workspace" }).getByRole("textbox");
  const [cb, ib] = [await combo.boundingBox(), await ws.boundingBox()];
  expect(cb!.width).toBe(ib!.width);
  expect(cb!.height).toBe(32);
  const style = (l: Locator) => l.evaluate((e) => {
    const c = getComputedStyle(e);
    return [c.borderTopWidth, c.borderTopColor, c.borderTopLeftRadius, c.backgroundColor].join(" ");
  });
  await page.mouse.move(0, 0);
  await expect.poll(async () => (await style(combo)) === (await style(ws))).toBe(true);
  // 點開：浮動卡片 (不推動下面的列)、目前選項有勾號
  const wsTop = (await ws.boundingBox())!.y;
  await combo.click();
  await expect(list).toBeVisible();
  expect((await ws.boundingBox())!.y).toBe(wsTop);
  await expect(list.getByRole("option")).toHaveText(["auto", "podman", "docker"]);
  await expect(list.getByRole("option", { name: "auto" })).toHaveAttribute("aria-selected", "true");
  await expect(list.getByRole("option", { name: "auto" }).locator("svg")).toHaveCount(1);
  await expect(list.getByRole("option", { name: "docker" }).locator("svg")).toHaveCount(0);
  const lb = (await list.boundingBox())!;
  expect(lb.width).toBe(cb!.width);
  // Esc 關閉、不改值
  await page.keyboard.press("Escape");
  await expect(list).toBeHidden();
  await expect(combo).toHaveText("auto");
  await expect(combo).toBeFocused();
  // 鍵盤：下 → 展開；下、下 → docker；Enter 選取
  await page.keyboard.press("ArrowDown");
  await expect(list).toBeVisible();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await expect(combo).toHaveAttribute("aria-activedescendant", (await list.getByRole("option", { name: "docker" }).getAttribute("id"))!);
  await page.keyboard.press("Enter");
  await expect(list).toBeHidden();
  await expect(combo).toHaveText("docker");
  await expect(page.locator(".savebar").getByRole("button", { name: "儲存" })).toBeEnabled();
  // 上 → 展開於 docker；上 → podman；Enter
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("Enter");
  await expect(combo).toHaveText("podman");
  // 點外面關閉
  await combo.click();
  await expect(list).toBeVisible();
  await page.locator("main h1").click();
  await expect(list).toBeHidden();
  // 滑鼠選取
  await choose(page, "容器引擎", "auto");
  await expect(combo).toHaveText("auto");
  await expect(page.locator(".savebar").getByRole("button", { name: "儲存" })).toBeDisabled();
  // 篩選列的下拉也是同一個元件
  await page.goto("/#/tasks");
  await expect(page.getByRole("combobox", { name: "狀態" })).toHaveText("狀態未結束");
  await expect(page.locator(".filters select")).toHaveCount(0);
  await expectClean(page, w);
});

test("高度與垂直置中：輸入框、下拉、按鈕、開關 32px；同一列中心差 ≤ 1px", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  const check = async () => {
    const rows = await page.locator(".frow").evaluateAll((els) =>
      els.map((row) => {
        const label = row.querySelector(".frow-k")!.getBoundingClientRect();
        const items = [...row.querySelectorAll(".frow-c > *:not(.frow-e)")].map((e) => {
          const target = e.classList.contains("sel") ? e.querySelector(".sel-btn")! : e;
          const r = target.getBoundingClientRect();
          return { cls: target.className, h: r.height, mid: r.top + r.height / 2, top: r.top };
        });
        return { label: label.top + label.height / 2, items, text: row.textContent };
      }),
    );
    expect(rows.length).toBeGreaterThan(0);
    for (const r of rows) {
      for (const it of r.items) {
        // 清單的多行輸入框：標籤對齊第一行 (輸入框上緣 + 16px)
        if (/\barea\b/.test(it.cls)) {
          expect(Math.abs(it.top + 16 - r.label), `${r.text} ${it.cls}`).toBeLessThanOrEqual(1);
          continue;
        }
        if (/\b(inp|sel-btn|switch|linkbtn|pend|frow-t)\b/.test(it.cls)) expect(it.h, `${r.text} ${it.cls}`).toBe(32);
        expect(Math.abs(it.mid - r.label), `${r.text} ${it.cls}`).toBeLessThanOrEqual(1);
      }
    }
  };
  for (const s of ["general", "agent", "gitlab", "permissions", "db", "webui", "secrets"]) {
    await page.goto(`/#/settings/${s}`);
    await expect(page.locator(".frow").first()).toBeVisible();
    await settle(page);
    await check();
  }
  // 底部列的按鈕與篩選列的元件
  await page.goto("/#/settings/agent");
  for (const b of await page.locator(".savebar .btn").all()) expect((await b.boundingBox())!.height).toBe(32);
  await page.goto("/#/settings/packages");
  const f = await page.locator(".filters > *").evaluateAll((els) => els.map((e) => [e.getBoundingClientRect().height, e.getBoundingClientRect().top + e.getBoundingClientRect().height / 2]));
  for (const [h, mid] of f) {
    expect(h).toBe(32);
    expect(Math.abs(mid! - f[0]![1]!)).toBeLessThanOrEqual(1);
  }
  await expectClean(page, w);
});

test("Secret：舊版的 github token 還存著時說明不再使用，不能輸入", async ({ page }) => {
  await login(page);
  await page.route("**/api/settings/secrets", (r) => r.fulfill({ json: [{ name: "github", set: true, updated: null }] }));
  await page.goto("/#/settings/secrets");
  const row = page.locator(".frow").last();
  await expect(row).toContainText("不再使用，請改用 GitHub App");
  await expect(row.locator("input")).toHaveCount(0);
  await row.getByRole("link", { name: "GitHub App" }).click();
  await expect(page).toHaveURL(/#\/settings\/github$/);
});

test("Secret：只寫、不回填、不顯示輸入的值；只有 4 個名稱 (沒開 GitHub 時不列它的)", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  await page.goto("/#/settings/secrets");
  await expect(page.locator("main h1")).toHaveText("設定");
  const rows = page.locator(".frow");
  await expect(rows.locator(".frow-k")).toHaveText([/^anthropic-api-key/, /^claude-oauth-token/, /^gitlab-bot-token/]);
  await expect(page.locator("main")).not.toContainText("web-password");
  await expect(page.locator("main")).not.toContainText("db-password");
  const key = page.getByLabel("anthropic-api-key");
  await expect(key).toHaveAttribute("type", "password");
  await expect(key).toHaveAttribute("placeholder", "輸入新值");
  await expect(key).toHaveValue("");
  await expect(page.getByLabel("claude-oauth-token")).toHaveAttribute("placeholder", "輸入新值以更換");
  await expect(rows.locator(".sec-at")).toHaveText(["未設定", /^設定於 \d{4}-\d{2}-\d{2}$/, /^設定於 \d{4}-\d{2}-\d{2}$/]);
  const save = page.locator(".savebar").getByRole("button", { name: "儲存" });
  await expect(save).toBeDisabled();
  // 前端檢查
  await key.fill("has space");
  await save.click();
  await expect(page.locator(".frow-e")).toHaveText("只能用可見的 ASCII 字元 (不含空白)");
  const secret = "sk-ant-E2E_SECRET_VALUE_123";
  await key.fill(secret);
  await page.getByLabel("claude-oauth-token").fill(`${secret}-2`);
  await save.click();
  // 寫入後清空，placeholder 換成設定日期；值不在畫面上
  await expect(key).toHaveValue("");
  await expect(key).toHaveAttribute("placeholder", "輸入新值以更換");
  await expect(page.locator(".frow", { has: key }).locator(".sec-at")).toHaveText(/^設定於 \d{4}-\d{2}-\d{2}$/);
  await expect(save).toBeDisabled();
  // agent 容器與 core daemon 在套用後才拿到新值：橫幅提示
  await expect(page.getByRole("status")).toHaveText("已儲存；套用後才會生效");
  await expect(page.getByRole("region", { name: "套用設定" })).toContainText("有設定還沒套用");
  expect(await page.content()).not.toContain(secret);
  expect(await (await page.request.get("/__e2e/secret-writes")).json()).toEqual(expect.arrayContaining(["anthropic-api-key", "claude-oauth-token"]));
  // 任何 API 回應都不含值
  const r = await page.evaluate(async () => {
    const t = localStorage.getItem("uran.csrf")!;
    const res = await fetch("/api/settings/secrets", { headers: { "X-Uran-CSRF": t } });
    return res.text();
  });
  expect(r).not.toContain(secret);
  await expectClean(page, w);
});

test("Agent：面板的用量與用量分析同一個畫面；沒有回報的 Auto 執行顯示 hook 警示", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  await page.goto("/#/agents");
  const card = (name: string) => page.locator(".acard").filter({ has: page.getByRole("heading", { name, exact: true }) });
  await card("reviewer").getByRole("link", { name: "reviewer 的詳細" }).click();
  const blade = page.locator("main");
  await page.getByRole("navigation", { name: "Agent 的區塊" }).getByRole("link", { name: "用量" }).click();
  // 與用量分析同一個畫面，只看這個 Agent
  const usage = blade.getByRole("region", { name: "用量" });
  await expect(usage.getByRole("heading", { name: /^用量/ })).toContainText("最後回報");
  await expect(usage.getByRole("button", { name: "7 天", exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect(usage.getByRole("combobox", { name: "Agent" })).toHaveCount(0);
  await expect(usage.getByRole("alert")).toHaveCount(0);
  await page.getByRole("navigation", { name: "位置" }).getByRole("link", { name: "Agent" }).click();
  await card("main").getByRole("link", { name: "main 的詳細" }).click();
  await page.getByRole("navigation", { name: "Agent 的區塊" }).getByRole("link", { name: "用量" }).click();
  await expect(blade.getByRole("region", { name: "用量" }).getByRole("alert")).toContainText("hook 可能被公司的設定停用");
  await expectClean(page, w);
});

test("Agent 頁：有程序的 agent 有資源，沒有程序的沒有；沒有待辦與交接的區段", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  await page.goto("/#/agents");
  const card = (name: string) => page.locator(".acard").filter({ has: page.getByRole("heading", { name, exact: true }) });
  await expect(page.getByRole("navigation", { name: "檢視" })).toHaveCount(0);
  // 有程序的 agent：面板有資源
  await card("main").getByRole("link", { name: "main 的詳細" }).click();
  const blade = page.locator("main");
  await expect(blade.getByRole("region", { name: "待辦" })).toHaveCount(0);
  await expect(blade.getByRole("region", { name: "交接" })).toHaveCount(0);
  const menu = page.getByRole("navigation", { name: "Agent 的區塊" });
  await menu.getByRole("link", { name: "程序" }).click();
  await expect(blade.locator("figure.ch-pie")).toHaveCount(2);
  expect(await page.locator("main img, aside img, main script").count()).toBe(0);
  // 沒有程序 (容器沒在執行) 的 agent：面板有設定，沒有資源
  await page.goto("/#/agents/reviewer");
  await expect(blade.getByRole("heading", { level: 1 })).toHaveText("reviewer");
  await expect(menu.getByRole("link", { name: "程序" })).toHaveCount(0);
  await expect(blade.locator("figure.ch-pie")).toHaveCount(0);
  // 沒有程序時 ?section=procs 回到基本資料
  await page.goto("/#/agents/reviewer?section=procs");
  await expect(menu.getByRole("link", { name: "基本資料" })).toHaveAttribute("aria-current", "page");
  await page.goto("/#/agents/auto-1?section=procs");
  await expect(blade.getByRole("heading", { level: 1 })).toHaveText("auto-1");
  await expect(blade.getByRole("region", { name: "程序" }).locator("table tbody tr")).toHaveCount(1);
  await expectClean(page, w);
});

test("設定：GitLab 的相關 MR 上限 (說明、伺服器拒絕範圍外的值、儲存)", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  // GitLab 的 MR、Issue 是左側選單的子項目 (沒有頁內的區段導覽)
  await page.goto("/#/settings/gitlab");
  await expect(page.getByRole("navigation", { name: "區段" })).toHaveCount(0);
  await page.getByRole("navigation", { name: "設定" }).getByRole("link", { name: "MR、Issue" }).click();
  await expect(page).toHaveURL(/#\/settings\/gitlab-mr$/);
  const row = page.locator(".frow", { hasText: "相關 MR 上限" });
  const input = page.getByLabel("相關 MR 上限");
  await expect(input).toHaveValue("5");
  await row.getByRole("button", { name: "說明" }).hover();
  await expect(page.locator(".tip-layer")).toContainText("每次都要你核准");
  await expect(page.locator("main")).not.toContainText("--yes");
  const save = page.locator(".savebar").getByRole("button", { name: "儲存" });
  await input.fill("21");
  await save.click();
  await expect(page.getByRole("alert")).toContainText("gitlab.mr.max_related must be 1..=20");
  w.console = w.console.filter((m) => !m.includes("status of 409"));
  await input.fill("10");
  const post = page.waitForRequest((r) => r.url().endsWith("/api/settings/config") && r.method() === "POST");
  await save.click();
  expect((await post).postDataJSON()).toEqual({ changes: [{ key: "gitlab.mr.max_related", value: 10 }] });
  await expect(page.locator(".savebar-n")).toHaveText("");
  await page.reload();
  await expect(page.getByLabel("相關 MR 上限")).toHaveValue("10");
  // 恢復 (其他測試沿用預設值)
  await page.getByLabel("相關 MR 上限").fill("5");
  await save.click();
  await expect(save).toBeDisabled();
  await expectClean(page, w);
});

test("設定 → 資料庫：轉送到主機 (預設關閉；開關在這頁最上面，與「功能」的相同；db 關著時沒有轉送；暫時、永久要確認；停用 db 一併移除)", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  await page.goto("/#/settings/db");
  const card = page.getByRole("region", { name: "轉送到主機" });
  const nav = page.getByRole("navigation", { name: "設定" }).getByRole("link", { name: "資料庫" });
  // 預設關閉：只有開關，沒有轉送的設定
  await expect(card).toHaveCount(0);
  await expect(page.getByRole("region", { name: "狀態" })).toHaveCount(0);
  const save = page.locator(".savebar").getByRole("button", { name: "儲存" });
  const toggle = async (section: "features" | "db") => {
    await page.goto(`/#/settings/${section}`);
    await page.getByRole("switch", { name: section === "db" ? "啟用" : "資料庫" }).click();
    await save.click();
    await expect(save).toBeDisabled();
    // 儲存中按鈕也停用：等存好 (沒有未儲存的變更) 才換頁
    await expect(page.locator(".savebar-n")).toHaveText("");
  };
  await toggle("db");
  await expect(card.getByLabel("主機 port")).toHaveValue("15432");
  await expect(card).not.toContainText("轉送中");
  // 讓 Agent 建立 database：預設關閉，選到時寫出後果
  const own = page.getByRole("switch", { name: "建立與刪除 database" });
  await expect(own).not.toBeChecked();
  await own.click();
  await expect(page.getByText("任何 Agent 都能刪除其他 Agent 建立的 database")).toBeVisible();
  await save.click();
  await expect(save).toBeDisabled();
  await expect(page.locator(".savebar-n")).toHaveText("");
  await page.reload();
  await expect(own).toBeChecked();
  // 說明在 ⓘ，不顯示密碼
  await card.getByRole("button", { name: "怎麼取得" }).click();
  await expect(card.locator("code")).toHaveText("uran db url");
  await expect(card).not.toContainText("password");
  // port 檢查
  await card.getByLabel("主機 port").fill("22");
  await card.getByRole("button", { name: "暫時轉送" }).click();
  await expect(card.getByRole("alert")).toContainText("1024–65535");
  await card.getByLabel("主機 port").fill("15432");
  // 暫時：期間與風險，送出 forward.db
  await card.getByRole("button", { name: "暫時轉送" }).click();
  const dlg = page.getByRole("dialog", { name: "暫時轉送資料庫" });
  await expect(dlg).toContainText("agent_db_user");
  const post = page.waitForRequest((r) => r.url().endsWith("/api/forwards/db"));
  await dlg.getByRole("button", { name: "確認轉送" }).click();
  expect((await post).postDataJSON()).toEqual({ port: 15432, minutes: 30, permanent: false });
  await expect(card).toContainText("127.0.0.1:15432");
  await expect(card).toContainText("剩餘");
  // 暫時的直接停止
  await card.getByRole("button", { name: "停止轉送 15432" }).click();
  await expect(card.getByLabel("主機 port")).toBeVisible();
  // 永久：先確認
  await card.getByRole("button", { name: "永久轉送" }).click();
  const confirm = page.getByRole("dialog", { name: "永久轉送資料庫" });
  await expect(confirm).toContainText("寫進設定");
  await confirm.getByRole("button", { name: "確認永久轉送" }).click();
  await expect(card.locator(".env-period")).toHaveText("永久");
  // Environment 頁不列出 db 的轉送
  await page.goto("/#/environments");
  await expect(page.locator("main")).not.toContainText("127.0.0.1:15432");
  // 停用 db：永久轉送一併移除
  await toggle("db");
  // 關掉後留在這頁，可以再打開；離開後左側不列出，在「功能」打開
  await expect(card).toHaveCount(0);
  await expect(page.getByRole("switch", { name: "啟用" })).not.toBeChecked();
  await expect(nav).toBeVisible();
  await page.goto("/#/settings/features");
  await expect(nav).toHaveCount(0);
  await toggle("features");
  await nav.click();
  await expect(card.getByLabel("主機 port")).toBeVisible();
  await expect(card.locator(".env-period")).toHaveCount(0);
  await expectClean(page, w);
});

test("設定：LSP 語言 (三個勾選框、C# 顯示警告、依選項順序送出、順序不同不算修改)", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  await page.goto("/#/settings/agent");
  const group = page.getByRole("group", { name: "LSP 語言" });
  const ts = group.getByRole("checkbox", { name: "TypeScript" });
  const cs = group.getByRole("checkbox", { name: "C#" });
  await expect(group.getByRole("checkbox")).toHaveCount(3);
  await expect(group.getByRole("note")).toHaveCount(0);
  const save = page.locator(".savebar").getByRole("button", { name: "儲存" });
  await cs.check();
  await expect(group.getByRole("note")).toContainText("repo 的程式");
  await ts.check();
  const post = page.waitForRequest((r) => r.url().endsWith("/api/settings/config") && r.method() === "POST");
  await save.click();
  expect((await post).postDataJSON()).toEqual({ changes: [{ key: "agent.lsp", value: ["typescript", "csharp"] }] });
  await expect(page.locator(".savebar-n")).toHaveText("");
  await page.reload();
  await expect(page.getByRole("group", { name: "LSP 語言" }).getByRole("checkbox", { name: "C#" })).toBeChecked();
  // 取消再勾回：不算修改
  await cs.uncheck();
  await cs.check();
  await expect(save).toBeDisabled();
  // 恢復 (其他測試沿用預設值)
  await cs.uncheck();
  await ts.uncheck();
  await save.click();
  await expect(save).toBeDisabled();
  await expectClean(page, w);
});

test("設定：版本唯讀，agent image 過舊時顯示天數", async ({ page }) => {
  const w = await watch(page);
  await login(page);
  await page.goto("/#/settings/version");
  const row = (label: string) => page.locator(".frow").filter({ has: page.getByText(label, { exact: true }) });
  await expect(row("Claude Code")).toContainText("2.1.335");
  await expect(row("Claude Code").locator(".tag")).toHaveText("新版 2.1.353");
  await expect(row("Claude Code").getByRole("button", { name: "更新" })).toBeVisible();
  await expect(row("上次檢查新版")).toContainText(/\d{4}-\d{2}-\d{2} \d{2}:\d{2}/);
  // 改成環境元件，版本在環境頁看
  await expect(row("Playwright")).toHaveCount(0);
  await expect(row("Chromium")).toHaveCount(0);
  await expect(row("Agent image").locator(".tag")).toHaveText("建議重建");
  await expect(row("Agent image").locator("[data-tip]")).toHaveAttribute("data-tip", /已安裝 9 天/);
  await expect(row("Agent image")).toContainText("uran start --rebuild");
  await expect(page.locator(".savebar")).toHaveCount(0);
  await expect(page.locator(".form input, .form button:not(.copy-btn):not(.set-info-btn):not(:has-text('更新'))")).toHaveCount(0);
  await expectClean(page, w);
});

test("設定：版本頁更新 Claude Code：確認後在背景進行，失敗可以再試，完成後自動換成新版", async ({ page, request }) => {
  await request.get("/__e2e/reset");
  const w = await watch(page);
  await login(page);
  await page.goto("/#/settings/version");
  const row = page.locator(".frow").filter({ has: page.getByText("Claude Code", { exact: true }) });
  const start = row.getByRole("button", { name: "更新" });
  const dialog = page.getByRole("dialog", { name: "更新 Claude Code" });
  const end = async (q = "") => ((await (await request.get(`/__e2e/claude-update${q}`)).json()) as { was: boolean }).was;
  await start.click();
  await expect(dialog).toContainText("不中斷，結束後換上新版");
  await expect(dialog).toContainText("uran-bg");
  await dialog.getByRole("button", { name: "取消" }).click();
  expect(await end("?error=x")).toBe(false);

  await start.click();
  await dialog.getByRole("button", { name: "更新" }).click();
  await expect(row.getByRole("status")).toContainText("更新中");
  await expect(start).toHaveCount(0);
  expect(await end(`?error=${encodeURIComponent("`uran update claude` failed (exit status: 1); see the daemon log")}`)).toBe(true);
  await expect(row).toContainText("上次更新失敗：uran update claude 執行失敗", { timeout: 15_000 });

  await start.click();
  await dialog.getByRole("button", { name: "更新" }).click();
  await expect(row.getByRole("status")).toContainText("更新中");
  await expect(row).not.toContainText("上次更新失敗");
  await end();
  await expect(row).toContainText("2.1.353", { timeout: 15_000 });
  await expect(start).toHaveCount(0);
  await expect(row.locator(".tag")).toHaveCount(0);
  await request.get("/__e2e/reset");
  await expectClean(page, w);
});

test("勾選後表格列不跑版：仍是表格列，儲存格與表頭對齊", async ({ page }) => {
  await login(page);
  for (const route of ["/#/tasks", "/#/settings/packages", "/#/settings/network"]) {
    await page.goto(route);
    const row = page.locator("tbody tr").filter({ has: page.locator("input[type=checkbox]:enabled") }).first();
    await row.locator("input[type=checkbox]").check();
    await expect(row).toHaveClass(/picked/);
    expect(await row.evaluate((r) => getComputedStyle(r).display), route).toBe("table-row");
    const heads = await page.locator("thead th").evaluateAll((ths) => ths.map((th) => Math.round(th.getBoundingClientRect().left)));
    const cells = await row.locator("td").evaluateAll((tds) => tds.map((td) => Math.round(td.getBoundingClientRect().left)));
    expect(cells, route).toEqual(heads);
  }
});
