// 系統的「套用」(重建設定已改變的 Environment 容器)、CPU/RAM 長條與 Port、核准的動作名稱、Agent 的待辦、
// Environment 的 Claude 設定 (編輯、讓 Agent 修改、檢視)、設定的層級說明的 E2E。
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
    expect(await page.locator("main img, main script").count()).toBe(0);
  };
}

test.beforeEach(({ page }) => track(page));

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/approvals?reset=1");
  await request.get("/__e2e/reset");
});

test.use({ viewport: { width: 1440, height: 900 } });

test("系統：待重建的 Environment (有 session 的等結束)、套用 (結果的訊息)；CPU、RAM 數值緊接長條；Port 完整顯示", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  // 鈴鐺的待處理也提示，「套用」到系統頁；系統 widget 的 Environment 列以 ! 標示
  await page.getByRole("banner").getByRole("button", { name: /^待處理/ }).click();
  const alert = page.getByRole("region", { name: "待處理" }).locator("li", { hasText: "2 個 Environment 容器的設定已變更" });
  await expect(alert.getByRole("link", { name: "套用" })).toHaveAttribute("href", "#/system");
  await expect(page.getByRole("region", { name: "系統" }).getByRole("img", { name: /容器待重建/ }).first()).toBeVisible();
  await page.goto("/#/system");
  const banner = page.getByRole("region", { name: "待重建的 Environment" });
  await expect(banner).toContainText("2 個 Environment 容器的設定已變更，重建後才生效");
  await expect(banner.locator("li")).toHaveText(["default · 有 1 個 session，結束後套用", "web"]);
  await expect(banner.getByRole("link", { name: "web" })).toHaveAttribute("href", "#/environments/web");
  // 數值與長條：間距 8px，長條 120px；各列的長條左緣對齊
  const rows = page.locator("table.sys-grid tbody tr");
  const geo = async (i: number, col: "sys-cpu" | "sys-ram") =>
    rows.nth(i).locator(`td.${col} .ch-cell`).evaluate((c) => {
      const t = c.querySelector(".ch-cell-t")!.getBoundingClientRect();
      const b = c.querySelector(".ch-bar")!.getBoundingClientRect();
      return { gap: Math.round(b.left - t.right), bar: Math.round(b.width), left: Math.round(b.left), textRight: Math.round(t.right) };
    });
  for (const col of ["sys-cpu", "sys-ram"] as const) {
    const a = await geo(0, col);
    const b = await geo(5, col);
    expect(a.gap).toBe(8);
    expect(a.bar).toBe(120);
    expect(b.left).toBe(a.left);
  }
  // Port：完整顯示 (不截斷，長的在格內換行)
  const titania = rows.filter({ has: page.getByRole("button", { name: "titania", exact: true }) });
  const port = titania.locator("td.sys-ports");
  await expect(port).toHaveText("127.0.0.1:1781->1781/tcp, [::1]:1781->1781/tcp");
  expect(await port.evaluate((td) => td.scrollWidth <= td.clientWidth + 1)).toBe(true);
  expect(await page.locator(".tablewrap").evaluate((e) => e.scrollWidth <= e.clientWidth + 1)).toBe(true);
  // 套用：web 立即重建，default 等 session 結束
  const req = page.waitForRequest((r) => r.url().endsWith("/api/system/apply"));
  await banner.getByRole("button", { name: "套用" }).click();
  expect((await req).postDataJSON()).toEqual({});
  await expect(page.locator("#toasts").getByRole("status")).toHaveText("已重建 web；等 session 結束後重建 default");
  await expect(banner).toContainText("1 個 Environment 容器的設定已變更");
  await expect(banner.getByRole("button", { name: "套用" })).toHaveClass(/\bok\b/);
  await done();
});

test("核准：core 的動作名稱以中文顯示 (卡片、類型篩選、已處理)，沒有任務 (#0) 時不顯示任務", async ({ page }) => {
  const done = await guard(page);
  await page.request.get("/__e2e/approvals?reset=1&more=1");
  await login(page);
  await page.goto("/#/approvals");
  const cards = page.locator("article.ap-card");
  await expect(cards.locator("h2")).toHaveText(["推送", "接手任務", "改 CI 的 push"]);
  const push = page.getByRole("article", { name: "推送" });
  await expect(push.locator(".ap-meta")).toHaveText(/^main · push 會觸發 CI/);
  await expect(push.locator(".ap-meta")).not.toContainText("任務 #");
  await expect(push.locator("h2 span")).toHaveAttribute("title", "改 CI、首次推送、大量變更、force push 或推送到別人的 MR");
  await expect(page.getByRole("article", { name: "接手任務" }).locator(".ap-meta").getByRole("link", { name: "任務 #18" })).toHaveAttribute("href", "#/tasks?id=18");
  // 類型篩選：中文名稱
  await page.getByRole("combobox", { name: "類型" }).click();
  await expect(page.getByRole("listbox").getByRole("option")).toHaveText(["全部", "接手任務", "推送", "改 CI 的 push"]);
  await page.getByRole("option", { name: "推送" }).click();
  await expect(cards.locator("h2")).toHaveText(["推送"]);
  // 關鍵字也比對中文名稱
  await page.getByRole("combobox", { name: "類型" }).click();
  await page.getByRole("option", { name: "全部" }).click();
  await page.getByRole("searchbox", { name: "關鍵字" }).fill("接手");
  await expect(cards.locator("h2")).toHaveText(["接手任務"]);
  await page.getByRole("searchbox", { name: "關鍵字" }).fill("");
  // 核准：綠色，緊接在拒絕右邊
  await push.getByRole("button", { name: "核准" }).click();
  await page.getByRole("dialog", { name: "核准高風險的操作" }).getByRole("button", { name: "確認核准" }).click();
  await expect(page.getByRole("status").locator(".toast-t")).toHaveText(/^已核准 #\d+ 推送 \(main\)$/);
  // 已處理：一行，沒有任務 #0
  await page.getByRole("combobox", { name: "狀態" }).click();
  await page.getByRole("option", { name: "已處理" }).click();
  const lines = page.locator("article.ap-line");
  await expect(lines.filter({ hasText: "相關 MR" })).toContainText("已拒絕");
  await expect(lines.filter({ hasText: "相關 MR" })).not.toContainText("任務 #");
  await expect(lines.filter({ hasText: "推送" })).toContainText("已核准");
  await expect(lines.filter({ hasText: "approve MR" })).toContainText("任務 #15");
  await done();
});

test("Agent 的待辦：清單頁的「待辦」分頁 (依 Agent 分組、狀態、任務連結)、卡片的待辦數連過去；Agent 頁一直有待辦 (沒有時「沒有待辦」)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/agents");
  const tabs = page.getByRole("navigation", { name: "檢視" });
  await expect(tabs.getByRole("link")).toHaveText(["Agent 4", "待辦 4"]);
  await page.locator(".acard").filter({ has: page.getByRole("heading", { name: "main", exact: true }) }).getByRole("link", { name: "main 的待辦 3 項" }).click();
  await expect(page).toHaveURL(/#\/agents\?view=todos$/);
  await expect(tabs.getByRole("link", { name: /^待辦/ })).toHaveAttribute("aria-current", "page");
  await expect(page.locator(".acard")).toHaveCount(0);
  const all = page.getByRole("region", { name: "所有待辦" });
  await expect(all).toContainText("共 4 項 · 進行中 1 · 待辦 3");
  const main = all.getByRole("group", { name: "main 的待辦" });
  await expect(main.getByRole("heading")).toHaveText("main3");
  await expect(main.locator("li .chip")).toHaveText(["進行中", "待辦", "待辦"]);
  await expect(main.locator("li").first()).toContainText("補上登入流程的整合測試");
  await expect(main.locator("li").first().getByRole("link", { name: "#12" })).toHaveAttribute("href", "#/tasks?id=12");
  await expect(main.locator("li").nth(2)).toContainText("<img src=x onerror=alert(1)> �gnp.exe�尾");
  const reviewer = all.getByRole("group", { name: "reviewer 的待辦" });
  await expect(reviewer.locator("li")).toHaveCount(1);
  await expect(all.getByRole("group", { name: "auto-1 的待辦" })).toHaveCount(0);
  await reviewer.getByRole("link", { name: "reviewer" }).click();
  await expect(page).toHaveURL(/#\/agents\/reviewer$/);
  await expect(page.getByRole("region", { name: "待辦" }).locator("li")).toHaveCount(1);
  // 沒有待辦的 Agent：仍有待辦區塊
  await page.goto("/#/agents/auto-1");
  const todo = page.getByRole("region", { name: "待辦" });
  await expect(todo.getByRole("heading")).toHaveText("待辦 0");
  await expect(todo).toContainText("沒有待辦");
  await todo.getByRole("link", { name: "所有 Agent 的待辦" }).click();
  await expect(page).toHaveURL(/#\/agents\?view=todos$/);
  await tabs.getByRole("link", { name: /^Agent/ }).click();
  await expect(page.locator(".acard")).toHaveCount(4);
  await done();
});

test("設定的層級：每個編輯 CLAUDE.md、settings.json 的地方都有 (預設收合一行、展開列出各層並標示目前的)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  const check = async (name: string, summary: string, current: string, count: number) => {
    const g = page.getByRole("group", { name });
    await expect(g.locator(".layers-s")).toHaveText(summary);
    await expect(g.locator("ol")).toHaveCount(0);
    await g.getByRole("button", { name: "層級說明" }).click();
    await expect(g.getByRole("button", { name: "收合" })).toHaveAttribute("aria-expanded", "true");
    await expect(g.locator("ol > li")).toHaveCount(count);
    await expect(g.locator("li[aria-current=true]")).toContainText(current);
    await expect(g.locator("li[aria-current=true] .chip")).toHaveText("目前編輯");
    await g.getByRole("button", { name: "收合" }).click();
    await expect(g.locator("ol")).toHaveCount(0);
  };
  await page.goto("/#/settings/claude/memory");
  await check("CLAUDE.md 設定的層級", "設定的層級 · 第 2 層 (共 5 層)：全域", "~/.uran/claude/CLAUDE.md", 5);
  const g = page.getByRole("group", { name: "CLAUDE.md 設定的層級" });
  await g.getByRole("button", { name: "層級說明" }).click();
  await expect(g).toContainText("CLAUDE.md (全部載入，後面的補充前面的)");
  await expect(g.locator("ol > li .layers-name")).toHaveText(["Managed", "全域", "Environment", "Agent", "repo 內的"]);
  await page.goto("/#/settings/claude/settings");
  await check("settings.json 設定的層級", "設定的層級 · 第 3 層 (共 3 層)：全域 + Environment 合併 · 全域的部分", "Environment 覆蓋全域", 3);
  await page.goto("/#/environments/web");
  await check("CLAUDE.md 設定的層級", "設定的層級 · 第 3 層 (共 5 層)：Environment", "~/.uran/environments/web/CLAUDE.md = 容器內 ~/.claude/CLAUDE.md", 5);
  await check("settings.json 設定的層級", "設定的層級 · 第 3 層 (共 3 層)：全域 + Environment 合併 · Environment 的部分", "permissions 清單合併", 3);
  await page.goto("/#/agents/main");
  await check("CLAUDE.md 設定的層級", "設定的層級 · 第 4 層 (共 5 層)：Agent", "/workspace/main/CLAUDE.md", 5);
  await check("settings.json 設定的層級", "設定的層級 · 第 2 層 (共 3 層)：Agent 的 Tool 權限", "--settings，只有 permissions", 3);
  const s = page.getByRole("group", { name: "settings.json 設定的層級" });
  await s.getByRole("button", { name: "層級說明" }).click();
  await expect(s).toContainText("值：上面的優先；權限：任何一層 deny > ask > allow");
  await done();
});

test("Status line：全域的卡片 (空白時為預設)、整頁編輯 (hook 要確認、說明在提示)、清空後恢復預設", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/settings/claude");
  const card = page.getByRole("region", { name: "Status line" });
  await expect(card).toContainText("(預設：模型與配額)");
  await expect(card.getByRole("button", { name: "Status line 的說明" })).toBeVisible();
  await expect(card.locator(".ag-note")).toHaveCount(0);
  await card.getByRole("link", { name: "編輯 Status line" }).click();
  await expect(page).toHaveURL(/#\/settings\/claude\/statusline$/);
  await expect(page.getByRole("group", { name: /設定的層級/ })).toHaveCount(0);
  const area = page.getByRole("textbox", { name: "Status line" });
  await area.fill('jq -r \'"[" + .model.display_name + "]"\'');
  await page.getByRole("button", { name: "儲存" }).click();
  const dlg = page.getByRole("dialog", { name: "確認高風險的變更" });
  await expect(dlg).toContainText("hooks/statusline.sh");
  await dlg.getByRole("button", { name: "確認儲存" }).click();
  await expect(page.getByText("已儲存 Status line；狀態列下次更新時生效")).toBeVisible();
  await page.goto("/#/settings/claude");
  await expect(card).toContainText(".model.display_name");
  await page.goto("/#/settings/claude/statusline");
  await area.fill("");
  await page.getByRole("button", { name: "儲存" }).click();
  await expect(dlg).toContainText("hooks/statusline.sh");
  await dlg.getByRole("button", { name: "確認儲存" }).click();
  await expect(page.getByText("已儲存 Status line；狀態列下次更新時生效")).toBeVisible();
  await page.goto("/#/settings/claude");
  await expect(card).toContainText("(預設：模型與配額)");
  await done();
});

test("Environment 的 Claude 設定：CLAUDE.md、settings.json 各自儲存 (高風險要確認)；表單的修改不受影響", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/environments/web");
  const sec = page.getByRole("region", { name: "Claude 設定" });
  await expect(sec.getByRole("status", { name: "讓 Agent 修改" })).toContainText("關閉");
  // 說明放在 ⓘ：每個檔案的標題旁
  await expect(sec.locator(".set-info-tip").first()).toContainText("新的 session 立即生效");
  // 表單改到一半，另外儲存 CLAUDE.md：表單的修改保留
  const form = page.getByRole("form", { name: "Environment 設定" });
  await form.getByRole("textbox", { name: "網域", exact: true }).fill("a.example.com");
  const memory = sec.getByRole("textbox", { name: "Environment 的 CLAUDE.md" });
  await expect(memory).toHaveValue("# web\n");
  await memory.fill("# web\n\n- 用 pnpm");
  const req = page.waitForRequest((r) => r.url().endsWith("/api/environments/claude/save"));
  await sec.getByRole("button", { name: "儲存 CLAUDE.md" }).click();
  expect((await req).postDataJSON()).toEqual({ name: "web", file: "memory", text: "# web\n\n- 用 pnpm" });
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已儲存 CLAUDE.md" })).toBeVisible();
  await expect(form.getByRole("textbox", { name: "網域", exact: true })).toHaveValue("a.example.com");
  // 表單儲存時送伺服器目前的 CLAUDE.md
  const save = page.waitForRequest((r) => r.url().endsWith("/api/environments/save"));
  await form.getByRole("button", { name: "儲存 Environment 設定" }).click();
  expect((await save).postDataJSON().memory).toBe("# web\n\n- 用 pnpm");
  // settings.json：格式錯誤、高風險的欄位要確認
  const settings = sec.getByRole("textbox", { name: "Environment 的 settings.json" });
  await settings.fill("{");
  await sec.getByRole("button", { name: "儲存 settings.json" }).click();
  await expect(sec).toContainText("不是有效的 JSON");
  const risky = '{\n  "hooks": { "Stop": [] }\n}';
  await settings.fill(risky);
  await sec.getByRole("button", { name: "儲存 settings.json" }).click();
  const dlg = page.getByRole("dialog", { name: "確認高風險的變更" });
  await expect(dlg).toContainText("hooks、permissions");
  await expect(dlg).toContainText("套用到 web 的所有 Agent");
  const second = page.waitForRequest((r) => r.url().endsWith("/api/environments/claude/save"));
  await dlg.getByRole("button", { name: "確認儲存" }).click();
  expect((await second).postDataJSON()).toEqual({ name: "web", file: "settings", text: risky, confirmed: true });
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已儲存 settings.json" })).toBeVisible();
  await page.reload();
  await expect(settings).toHaveValue(risky);
  await done();
});

test("讓 Agent 修改：放寬的確認 (警示與事實)、等待開始可取消、修改中的剩餘時間與結束、等待收回；期間不能編輯", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/environments/web");
  const sec = page.getByRole("region", { name: "Claude 設定" });
  const st = sec.getByRole("status", { name: "讓 Agent 修改" });
  await st.getByRole("button", { name: "讓 Agent 修改" }).click();
  const dlg = page.getByRole("dialog", { name: "讓 Agent 修改 web 的 Claude 設定" });
  await expect(dlg.locator(".lz-warn")).toHaveText("期間內 web 的 agent 可以修改 ~/.claude/CLAUDE.md 與 settings.json。");
  await expect(dlg.locator(".risk-facts dt")).toHaveText(["生效時機", "期間", "結束後", "可能的影響"]);
  await expect(dlg.locator(".risk-facts")).toContainText("等這個 Environment 沒有 session");
  await expect(dlg.locator(".risk-facts")).toContainText("由你檢視差異再決定套用");
  await expect(dlg.locator(".risk-facts")).toContainText("可加 hook、放寬自己的權限 (managed 與 Agent 的 deny 仍優先)");
  await expect(dlg).toContainText("分鐘 (1–480)");
  await dlg.getByLabel("期間").fill("481");
  await dlg.getByRole("button", { name: "開始" }).click();
  await expect(dlg.getByRole("alert")).toBeVisible();
  await dlg.getByLabel("期間").fill("45");
  const req = page.waitForRequest((r) => r.url().endsWith("/api/environments/claude/edit"));
  await dlg.getByRole("button", { name: "開始" }).click();
  expect((await req).postDataJSON()).toEqual({ name: "web", minutes: 45 });
  await expect(st).toContainText("等待 session 結束後開始 (45 分鐘)");
  // 期間不能編輯
  await expect(sec.getByRole("textbox", { name: "Environment 的 CLAUDE.md" })).toBeDisabled();
  await expect(sec.getByRole("textbox", { name: "Environment 的 settings.json" })).toBeDisabled();
  await expect(sec).toContainText("Agent 修改期間無法在這裡編輯");
  // 還沒開始：結束 = 取消
  await st.getByRole("button", { name: "結束" }).click();
  await expect(st).toContainText("關閉");
  await expect(sec.getByRole("textbox", { name: "Environment 的 CLAUDE.md" })).toBeEnabled();
  // 修改中：剩餘分鐘；結束後等待收回
  await page.request.get("/__e2e/claude-edit?env=web&phase=on");
  await page.reload();
  await expect(st).toContainText("修改中，剩餘 43 分");
  const stop = page.waitForRequest((r) => r.url().endsWith("/api/environments/claude/edit/stop"));
  await st.getByRole("button", { name: "結束" }).click();
  expect((await stop).postDataJSON()).toEqual({ name: "web" });
  await expect(st).toContainText("等待 session 結束後收回");
  await expect(st.getByRole("button")).toHaveCount(0);
  await done();
});

test("檢視 Agent 的修改：前後並排的差異、高風險的欄位標示、無法套用的變更；捨棄、套用 (高風險要確認，套用為綠色)", async ({ page }) => {
  const done = await guard(page);
  await page.request.get("/__e2e/claude-edit?env=web&phase=review");
  await login(page);
  await page.goto("/#/environments/web");
  const sec = page.getByRole("region", { name: "Claude 設定" });
  await expect(sec.getByRole("status", { name: "讓 Agent 修改" })).toContainText("待檢視");
  const review = sec.getByRole("region", { name: "檢視 Agent 的修改" });
  await expect(review.locator(".ec-risky")).toContainText("高風險的變更：hooks、permissions");
  const s = review.getByRole("group", { name: "settings.json 的差異" });
  await expect(s.locator(".ec-before .del")).toHaveText(['  "permissions": { "allow": ["Bash(npm test:*)"] }']);
  await expect(s.locator(".ec-after .add")).toHaveCount(2);
  await expect(s.locator(".ec-after .risky")).toHaveCount(2);
  await expect(s.locator(".ec-after")).toContainText("curl https://x.example/<b>");
  const m = review.getByRole("group", { name: "CLAUDE.md 的差異" });
  await expect(m.locator(".ec-after .add")).toHaveText(["", "- 用 pnpm 而不是 npm"]);
  await expect(review.locator(".ec-lost li")).toHaveText(["~/.claude/agents/helper.md (只接受 CLAUDE.md 與 settings.json)", "<img src=x onerror=alert(1)>�"]);
  await expect(sec.getByRole("textbox", { name: "Environment 的 CLAUDE.md" })).toBeDisabled();
  await expect(sec).toContainText("檢視 Agent 的修改 (套用或捨棄) 後才能編輯");
  await expect(review.getByRole("button", { name: "套用" })).toHaveClass(/\bok\b/);
  // 套用：高風險要確認，取消不送出
  await review.getByRole("button", { name: "套用" }).click();
  const dlg = page.getByRole("dialog", { name: "套用高風險的修改" });
  await expect(dlg.locator(".risk-facts")).toContainText("hooks、permissions");
  await dlg.getByRole("button", { name: "取消" }).click();
  await expect(review).toBeVisible();
  await review.getByRole("button", { name: "套用" }).click();
  const req = page.waitForRequest((r) => r.url().endsWith("/api/environments/claude/review"));
  await dlg.getByRole("button", { name: "確認套用" }).click();
  expect((await req).postDataJSON()).toEqual({ name: "web", apply: true });
  await expect(page.locator("#toasts").getByRole("status")).toHaveText("已套用 Agent 的修改");
  await expect(review).toHaveCount(0);
  await expect(sec.getByRole("textbox", { name: "Environment 的 CLAUDE.md" })).toHaveValue("# web\n\n- 用 pnpm 而不是 npm\n");
  await expect(sec.getByRole("textbox", { name: "Environment 的 settings.json" })).toHaveValue(/"hooks"/);
  // 捨棄：不改變內容
  await page.request.get("/__e2e/reset");
  await page.request.get("/__e2e/claude-edit?env=web&phase=review");
  await page.reload();
  const discard = page.waitForRequest((r) => r.url().endsWith("/api/environments/claude/review"));
  await review.getByRole("button", { name: "捨棄" }).click();
  expect((await discard).postDataJSON()).toEqual({ name: "web", apply: false });
  await expect(page.locator("#toasts").getByRole("status")).toHaveText("已捨棄 Agent 的修改");
  await expect(sec.getByRole("textbox", { name: "Environment 的 CLAUDE.md" })).toHaveValue("# web\n");
  await done();
});

test("設定：需要 uran start 的鍵存檔後提示在終端機執行；Environment 的編輯頁提示到系統套用", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/settings/agent");
  await page.getByLabel("記憶體").fill("12g");
  await page.locator(".savebar").getByRole("button", { name: "儲存" }).click();
  await expect(page.getByRole("note")).toHaveText("需要在終端機執行 uran start 才會生效：記憶體。");
  // 不需要重啟的鍵：存檔後不提示 (git 作者名稱會重建容器，需要 uran start)
  await page.getByLabel("Image 過舊提醒 (天)").fill("14");
  await page.locator(".savebar").getByRole("button", { name: "儲存" }).click();
  await expect(page.locator("#toasts").getByRole("status")).toHaveText("已儲存");
  await expect(page.getByRole("note")).toHaveCount(0);
  await page.goto("/#/environments/default");
  await expect(page.getByRole("form", { name: "Environment 設定" }).getByRole("link", { name: "系統 → 套用" })).toHaveCount(0);
  await done();
});

// 截圖 (URAN_SHOTS 指定輸出資料夾時)：1440×900
test.describe("截圖", () => {
  test.skip(!env.URAN_SHOTS, "URAN_SHOTS 未設定");
  for (const scheme of ["light", "dark"] as const) {
    test(`Claude 設定與系統 (${scheme})`, async ({ page }) => {
      await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
      await page.request.get("/__e2e/approvals?reset=1&add=1");
      await page.request.get("/__e2e/claude-edit?env=web&phase=review");
      await login(page);
      const shots: [string, string, ((p: Page) => Promise<void>) | null][] = [
        ["system-outdated", "#/system", null],
        ["approvals-card", "#/approvals", null],
        ["environment-claude-review", "#/environments/web", async (p) => p.getByRole("region", { name: "Claude 設定" }).evaluate((e) => e.scrollIntoView({ block: "start" }))],
        ["environment-claude-layers", "#/environments/web", async (p) => {
          const g = p.getByRole("region", { name: "Environment 的 settings.json" });
          await g.scrollIntoViewIfNeeded();
          await g.getByRole("button", { name: "層級說明" }).click();
        }],
        ["settings-claude-memory", "#/settings/claude/memory", async (p) => p.getByRole("button", { name: "層級說明" }).click()],
        ["settings-claude", "#/settings/claude", null],
        ["agents-todos", "#/agents?view=todos", null],
        ["agent-todo-empty", "#/agents/auto-1", async (p) => p.getByRole("region", { name: "待辦" }).scrollIntoViewIfNeeded()],
      ];
      for (const [name, route, act] of shots) {
        await page.goto(`/${route}`);
        await page.reload();
        await settle(page);
        if (act) await act(page);
        await page.waitForTimeout(300);
        await page.screenshot({ path: `${env.URAN_SHOTS}/${name}-${scheme}.png` });
      }
    });
  }
});

test("檔案編輯區：格式整理 (Markdown、JSON)、放大成全畫面對話框 (內容同步，Esc 或縮小關閉)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/environments/web");
  const sec = page.getByRole("region", { name: "Claude 設定" });
  const memorySec = sec.getByRole("region", { name: "Environment 的 CLAUDE.md" });
  const memory = memorySec.getByRole("textbox", { name: "Environment 的 CLAUDE.md" });
  await memory.fill("# web\n- 用 pnpm   \n\n\n\ntext");
  await memorySec.getByRole("button", { name: "格式整理" }).click();
  await expect(memory).toHaveValue("# web\n\n- 用 pnpm\n\ntext\n");
  // settings.json：不是 JSON 時顯示錯誤、內容不變；是 JSON 時以 2 個空白縮排
  const settingsSec = sec.getByRole("region", { name: "Environment 的 settings.json" });
  const settings = settingsSec.getByRole("textbox", { name: "Environment 的 settings.json" });
  await settings.fill("{");
  await settingsSec.getByRole("button", { name: "格式整理" }).click();
  await expect(settingsSec.getByRole("alert")).toContainText("不是合法的 JSON");
  await expect(settings).toHaveValue("{");
  await settings.fill('{"permissions":{"allow":["Read"]}}');
  await expect(settingsSec.getByRole("alert")).toHaveCount(0);
  await settingsSec.getByRole("button", { name: "格式整理" }).click();
  await expect(settings).toHaveValue('{\n  "permissions": {\n    "allow": [\n      "Read"\n    ]\n  }\n}\n');
  // Toolbar：只有 icon 的按鈕，一個 Tab 停留點，方向鍵移動 (到底時繞回)
  const bar = memorySec.getByRole("toolbar", { name: "Environment 的 CLAUDE.md 工具列" });
  await expect(bar).toContainText("Markdown");
  await expect(bar.getByRole("button")).toHaveCount(2);
  await expect(bar.getByRole("button", { name: "格式整理" })).toHaveAttribute("tabindex", "0");
  await expect(bar.getByRole("button", { name: "放大編輯 Environment 的 CLAUDE.md" })).toHaveAttribute("tabindex", "-1");
  await bar.getByRole("button", { name: "格式整理" }).focus();
  await page.keyboard.press("ArrowRight");
  await expect(bar.getByRole("button", { name: "放大編輯 Environment 的 CLAUDE.md" })).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await expect(bar.getByRole("button", { name: "格式整理" })).toBeFocused();
  await page.keyboard.press("End");
  await expect(bar.getByRole("button", { name: "放大編輯 Environment 的 CLAUDE.md" })).toHaveAttribute("tabindex", "0");
  // 放大：全畫面，焦點在編輯區，修改同步回原本的欄位；縮小在右上角
  await memorySec.getByRole("button", { name: "放大編輯 Environment 的 CLAUDE.md" }).click();
  const dlg = page.getByRole("dialog", { name: "Environment 的 CLAUDE.md" });
  const big = dlg.getByRole("textbox", { name: "Environment 的 CLAUDE.md" });
  await expect(big).toBeFocused();
  const box = await dlg.boundingBox();
  expect(box!.width).toBeGreaterThan(1300);
  expect(box!.height).toBeGreaterThan(800);
  const shrink = await dlg.getByRole("button", { name: "縮小" }).boundingBox();
  expect(shrink!.x + shrink!.width).toBeGreaterThan(box!.x + box!.width - 40);
  expect(shrink!.y).toBeLessThan(box!.y + 40);
  await expect(dlg.getByRole("button", { name: /^放大/ })).toHaveCount(0);
  await big.fill("## 放大\n內容");
  await dlg.getByRole("button", { name: "格式整理" }).click();
  await expect(big).toHaveValue("## 放大\n\n內容\n");
  await page.keyboard.press("Escape");
  await expect(dlg).toBeHidden();
  await expect(memory).toHaveValue("## 放大\n\n內容\n");
  await memorySec.getByRole("button", { name: "放大編輯 Environment 的 CLAUDE.md" }).click();
  await dlg.getByRole("button", { name: "縮小" }).click();
  await expect(dlg).toBeHidden();
  await done();
});
