// 核准卡片、Environment、Claude 設定、Mirror、轉送、MR 指定與轉移的 E2E。
// 假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Page } from "@playwright/test";
import { openSettingsLink } from "./settle";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

/** CSP 違規、頁面錯誤、alert；測試刻意觸發的 400、401、409 以外不可有 console 錯誤 */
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
    expect(await page.locator("main [style], aside [style], dialog [style]").count()).toBe(0);
  };
}

async function choose(page: Page, name: string, option: string) {
  await page.getByRole("combobox", { name, exact: true }).click();
  await page.getByRole("option", { name: option, exact: true }).click();
}

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/approvals?reset=1");
  await request.get("/__e2e/reset");
});

test("放不進摘要的留言：核准前先看全文 (純文字)，讀不到全文時不能核准，已處理的展開後也有全文", async ({ page }) => {
  const done = await guard(page);
  await page.request.get("/__e2e/approvals?reset=1&long=1");
  await login(page);
  await page.goto("/#/approvals");
  const card = page.getByRole("article").filter({ hasText: "在 group/app!34 留言" });
  await expect(card.getByRole("list", { name: "注意" })).toContainText("這裡只有前 100 個字");
  let posts = 0;
  page.on("request", (r) => {
    if (r.method() === "POST" && r.url().includes("/api/approvals/31/")) posts++;
  });
  // 讀不到全文：不能核准
  await page.route("**/api/approvals/31/text", (r) => r.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ id: 30, status: "pending", summary: "x", text: "別筆的內容" }) }));
  await card.getByRole("button", { name: "看全文後核准" }).click();
  const dlg = page.getByRole("dialog", { name: "看全文後核准" });
  await expect(dlg.getByText("Agent")).toBeVisible();
  await expect(dlg.getByRole("button", { name: "核准", exact: true })).toBeDisabled();
  await expect(dlg).not.toContainText("別筆的內容");
  await page.keyboard.press("Escape");
  await expect(dlg).toBeHidden();
  await page.unroute("**/api/approvals/31/text");
  await card.getByRole("button", { name: "看全文後核准" }).click();
  await expect(dlg.getByLabel("全文")).toContainText("最後一行 <img src=x onerror=alert(1)>");
  expect(await dlg.locator("img").count()).toBe(0);
  expect(posts).toBe(0);
  await dlg.getByRole("button", { name: "核准", exact: true }).click();
  await expect(dlg).toBeHidden();
  expect(posts).toBe(1);
  await choose(page, "狀態", "已處理");
  const line = page.locator("article.ap-line").filter({ hasText: "group/app!34" });
  await line.getByRole("button").click();
  await expect(line.getByLabel("全文")).toContainText("最後一行");
  await page.request.get("/__e2e/approvals?reset=1");
  await done();
});

test("核准：卡片依風險標示、先到期的在前、展開摘要、不可信的內容、篩選、拒絕與核准 (套用結果)、已處理為一行", async ({ page }) => {
  const done = await guard(page);
  await page.request.get("/__e2e/approvals?reset=1&add=1");
  await login(page);
  await expect(page.getByRole("banner").getByRole("link", { name: /^待核准/ })).toHaveAccessibleName("待核准 4");
  await page.goto("/#/approvals");
  const cards = page.locator("article.ap-card");
  // 依到期時間：auto untrusted (20 分)、package (50 分)、push (2 小時)、改 CI 的 push (23 小時)；動作名稱為中文 (不認得的照原樣)
  await expect(cards.locator("h2")).toHaveText(["不受信任的任務交給 Auto", "套件申請", "push", "改 CI 的 push"]);
  const untrusted = page.getByRole("article", { name: "不受信任的任務交給 Auto" });
  await expect(untrusted).toHaveClass(/ap-high/);
  await expect(untrusted.locator(".ap-risk")).toHaveText("高風險");
  await expect(untrusted.getByRole("list", { name: "注意" })).toHaveText("內容是不受信任的人寫的，請逐字看過");
  await expect(untrusted.locator("pre")).toContainText("Issue 內容：<img src=x onerror=alert(1)>");
  expect(await page.locator("main img").count()).toBe(0);
  await expect(untrusted.locator(".ap-meta")).toHaveText("auto-1 · 任務 #16");
  await expect(untrusted.getByRole("button", { name: "說明" })).toHaveAttribute("data-tip", /不受信任的人寫的/);
  await expect(untrusted.locator(".ap-left")).toHaveText(/^剩餘 (19|20) 分鐘$/);
  const pkg = page.getByRole("article", { name: "套件申請" });
  await expect(pkg).toHaveClass(/ap-medium/);
  await expect(page.getByRole("article", { name: "push", exact: true })).toHaveClass(/ap-low/);
  await expect(page.getByRole("article", { name: "改 CI 的 push" })).toHaveClass(/ap-high/);
  // 摘要只顯示前 5 行，展開看全部
  await expect(pkg.locator("pre")).not.toContainText("line 6");
  await pkg.getByRole("button", { name: "展開" }).click();
  await expect(pkg.locator("pre")).toContainText("line 6 (展開後才看得到)");
  await pkg.getByRole("button", { name: "收合" }).click();
  await expect(pkg.locator("pre")).not.toContainText("line 6");
  await expect(page.getByRole("article", { name: "push", exact: true }).getByRole("button", { name: "展開" })).toHaveCount(0);
  // 篩選：Agent、類型、關鍵字
  await choose(page, "Agent", "main");
  await expect(cards.locator("h2")).toHaveText(["push", "改 CI 的 push"]);
  await choose(page, "類型", "push");
  await expect(cards.locator("h2")).toHaveText(["push"]);
  await choose(page, "類型", "全部");
  await choose(page, "Agent", "全部");
  await page.getByRole("searchbox", { name: "關鍵字" }).fill("is-odd");
  await expect(cards.locator("h2")).toHaveText(["套件申請"]);
  await page.getByRole("searchbox", { name: "關鍵字" }).fill("");
  // 每張卡片自己的按鈕：靠右、拒絕在左、核准緊接在右 (綠色)
  const box = async (name: string) => (await untrusted.getByRole("button", { name }).boundingBox())!;
  const [denyBox, okBox, cardBox] = [await box("拒絕"), await box("核准"), (await untrusted.boundingBox())!];
  expect(denyBox.x).toBeLessThan(okBox.x);
  expect(okBox.x - (denyBox.x + denyBox.width)).toBeLessThanOrEqual(12);
  expect(cardBox.x + cardBox.width - (okBox.x + okBox.width)).toBeLessThanOrEqual(24);
  await expect(untrusted.getByRole("button", { name: "核准" })).toHaveClass(/\ballow high\b/);
  await expect(untrusted.getByRole("button", { name: "拒絕" })).toHaveClass("btn");
  const deny = page.waitForRequest((r) => r.url().endsWith("/api/approvals/5/deny"));
  await untrusted.getByRole("button", { name: "拒絕" }).click();
  await deny;
  await expect(page.getByRole("status").locator(".toast-t")).toHaveText(/^已拒絕 #\d+ 不受信任的任務交給 Auto \(.+\)$/);
  await expect(cards).toHaveCount(3);
  // 套件請求：核准後顯示套用的結果
  await pkg.getByRole("button", { name: "核准" }).click();
  await page.getByRole("dialog", { name: "看全文後核准" }).getByRole("button", { name: "核准", exact: true }).click();
  await expect(page.getByRole("status").locator(".toast-t")).toHaveText(/^已核准 #\d+ .+：added npm is-odd to the web environment$/);
  await expect(cards).toHaveCount(2);
  await expect(page.getByRole("banner").getByRole("link", { name: /^待核准/ })).toHaveAccessibleName("待核准 2");
  // 已處理：一行，沒有核准按鈕
  await choose(page, "狀態", "已處理");
  const lines = page.locator("article.ap-line");
  await expect(lines.filter({ hasText: "不受信任的任務交給 Auto" })).toContainText("已拒絕");
  await expect(lines.filter({ hasText: "套件申請" })).toContainText("已核准");
  await expect(page.locator("article.ap-card")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "核准" })).toHaveCount(0);
  for (const l of await lines.all()) expect((await l.boundingBox())!.height).toBeLessThanOrEqual(42);
  await done();
});

test("Environment：設定裡的獨立頁面、每個 Environment 的卡片；編輯 (整頁：模式、清單、生命週期)、新增、伺服器拒絕、刪除要確認、default 不可刪除", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await openSettingsLink(page, "管理環境");
  await expect(page).toHaveURL(/#\/environments$/);
  await expect(page.locator("main h1")).toHaveText("管理環境");
  await expect(page.locator("main")).toContainText("request_forward");
  const cards = page.locator("section.env-card");
  await expect(cards).toHaveCount(2);
  const web = page.getByRole("region", { name: "環境 web" });
  await expect(web).toContainText("已停止");
  await expect(web).toContainText("全域加上自己的 · 4 個");
  await expect(web).toContainText("只用自己的 · 2 個");
  await expect(web).toContainText("一直執行");
  const def = page.getByRole("region", { name: "環境 default" });
  await expect(def).toContainText("閒置 30 分鐘停止");
  // 使用中的 Agent 是 chip，點了到 Agent 頁
  await expect(def.locator(".env-sum a.env-agent")).toHaveText(["main", "auto-1"]);
  await expect(def.getByRole("link", { name: "auto-1", exact: true })).toHaveAttribute("href", "#/agents/auto-1");
  // default：整頁編輯，沒有刪除
  await def.getByRole("link", { name: "default", exact: true }).click();
  await expect(page).toHaveURL(/#\/environments\/default$/);
  await expect(page.locator("main h1")).toHaveText("default");
  await expect(page.getByRole("navigation", { name: "位置" }).getByRole("link", { name: "環境" })).toHaveAttribute("href", "#/environments");
  const form = page.getByRole("form", { name: "環境設定" });
  const bar = page.getByRole("toolbar", { name: "操作" });
  await expect(form).toContainText("api.anthropic.com 與 platform.claude.com 一律允許");
  await expect(bar.getByRole("button", { name: "刪除環境" })).toHaveCount(0);
  // 儲存按鈕在表單底部右側，名稱標明範圍；操作列只有整頁的動作
  const saveEnv = form.getByRole("button", { name: "儲存環境設定" });
  await expect(bar.getByRole("button")).toHaveText(["重新整理"]);
  await expect(form.getByRole("button").last()).toHaveText("儲存環境設定");
  const formBox = (await form.boundingBox())!;
  const boxBox = (await form.getByRole("region", { name: "網域" }).boundingBox())!;
  const saveBox = (await saveEnv.boundingBox())!;
  expect(saveBox.y).toBeGreaterThanOrEqual(boxBox.y + boxBox.height);
  // 一次只顯示一個區塊
  await expect(page.getByRole("region", { name: "Claude 設定" })).toBeHidden();
  expect(Math.abs(formBox.x + formBox.width - (saveBox.x + saveBox.width))).toBeLessThan(2);
  // 沒有修改時停用；改回原值也停用
  await expect(saveEnv).toBeDisabled();
  await page.getByRole("navigation", { name: "環境的區塊" }).getByRole("link", { name: "容器", exact: true }).click();
  await form.getByLabel("閒置多久停止 (分鐘，5–1440)").fill("31");
  await expect(saveEnv).toBeEnabled();
  await form.getByLabel("閒置多久停止 (分鐘，5–1440)").fill("30");
  await expect(saveEnv).toBeDisabled();
  await page.getByRole("navigation", { name: "環境的區塊" }).getByRole("link", { name: "網域", exact: true }).click();
  await choose(page, "網域與全域白名單", "全域加上自己的");
  await expect(saveEnv).toBeEnabled();
  await form.getByRole("textbox", { name: "網域", exact: true }).fill("evil.test");
  await saveEnv.click();
  await expect(page.locator("#toasts").getByRole("alert")).toContainText("evil.test is not allowed");
  await form.getByRole("textbox", { name: "網域", exact: true }).fill("docs.example.com\nregistry.example.com");
  await page.getByRole("navigation", { name: "環境的區塊" }).getByRole("link", { name: "容器", exact: true }).click();
  await form.getByLabel("閒置多久停止 (分鐘，5–1440)").fill("3");
  await saveEnv.click();
  await expect(form).toContainText("5 到 1440 分鐘");
  await form.getByLabel("閒置多久停止 (分鐘，5–1440)").fill("60");
  // CLAUDE.md 在下方的 Claude 設定編輯 (另外儲存)；表單不送
  await expect(form.getByRole("textbox", { name: /CLAUDE\.md/ })).toHaveCount(0);
  const save = page.waitForRequest((r) => r.url().endsWith("/api/environments/save"));
  await saveEnv.click();
  expect((await save).postDataJSON()).toEqual({
    name: "default",
    domains_mode: "append",
    domains: ["docs.example.com", "registry.example.com"],
    packages_mode: "inherit",
    npm: [],
    nuget: [],
    pypi: [],
    package_requests: "approve",
    lifecycle: "idle",
    idle_minutes: 60,
  });
  await expect(page.locator("#toasts").getByRole("status")).toHaveText("已儲存 default");
  await expect(page).toHaveURL(/#\/environments\/default\?section=container$/);
  // 儲存後重新讀取，回到停用
  await expect(saveEnv).toBeDisabled();
  // 瀏覽器的上一頁回到清單
  await expect(async () => {
    await page.goBack();
    await expect(page).toHaveURL(/#\/environments$/, { timeout: 500 });
  }).toPass();
  await expect(def).toContainText("全域加上自己的 · 5 個");
  await expect(def).toContainText("閒置 60 分鐘停止");
  // 有 Agent 使用時不能刪除 (直接開網址)
  await page.goto("/#/environments/web");
  await expect(bar.getByRole("button", { name: "刪除環境" })).toBeDisabled();
  await expect(page.locator(".detail .env-agents")).toContainText("使用中的 Agent");
  await expect(page.locator(".detail .env-agents").getByRole("link", { name: "reviewer" })).toHaveAttribute("href", "#/agents/reviewer");
  // 新增 (整頁)
  await page.goto("/#/environments");
  await bar.getByRole("button", { name: "新增環境" }).click();
  await expect(page).toHaveURL(/#\/environments\/_new$/);
  await expect(page.locator("main h1")).toHaveText("新增環境");
  // 新增：沒有操作列；「建立 Environment」不停用
  await expect(bar).toHaveCount(0);
  const create = form.getByRole("button", { name: "建立環境" });
  await expect(create).toBeEnabled();
  await expect(form.getByRole("button", { name: "儲存環境設定" })).toHaveCount(0);
  await form.getByLabel("名稱", { exact: true }).fill("-bad");
  await create.click();
  await expect(form).toContainText("小寫英文字母開頭");
  await form.getByLabel("名稱", { exact: true }).fill("data");
  await choose(page, "套件與全域白名單", "只用自己的");
  await form.getByLabel("PyPI").fill("pandas numpy");
  await choose(page, "清單外的套件請求", "拒絕");
  await choose(page, "生命週期", "一直執行");
  await expect(form.getByLabel("閒置多久停止 (分鐘，5–1440)")).toBeDisabled();
  await create.click();
  await expect(page).toHaveURL(/#\/environments\/data$/);
  await expect(page.locator("main h1")).toHaveText("data");
  await expect(page.locator("#toasts").getByRole("status")).toHaveText("已建立 data");
  // 刪除：確認後才送出，回到清單
  await bar.getByRole("button", { name: "刪除環境" }).click();
  const confirm = page.getByRole("dialog", { name: "刪除環境" });
  await expect(confirm.locator(".lz-warn")).toHaveText("刪除環境 data？");
  await expect(confirm.locator(".risk-facts")).toContainText("永久轉送、Agent 的 Secret一併移除");
  await confirm.getByRole("button", { name: "取消" }).click();
  await bar.getByRole("button", { name: "刪除環境" }).click();
  // 要輸入名稱才能刪除 (取消後重開為空白)
  await expect(confirm.getByLabel("輸入 data 確認")).toHaveValue("");
  await expect(confirm.getByRole("button", { name: "刪除" })).toBeDisabled();
  await confirm.getByLabel("輸入 data 確認").fill("data ");
  await expect(confirm.getByRole("button", { name: "刪除" })).toBeDisabled();
  await confirm.getByLabel("輸入 data 確認").fill("data");
  const del = page.waitForRequest((r) => r.url().endsWith("/api/environments/delete"));
  await confirm.getByRole("button", { name: "刪除" }).click();
  expect((await del).postDataJSON()).toEqual({ name: "data" });
  await expect(page).toHaveURL(/#\/environments$/);
  await expect(cards).toHaveCount(2);
  await expect(page.locator("#toasts").getByRole("status")).toHaveText("已刪除 data");
  // 舊的網址 (設定 → Environment) 轉到新頁面；設定沒有 Environment
  await page.goto("/#/settings/environment");
  await expect(page.locator("main h1")).toHaveText("管理環境");
  await page.goto("/#/settings/general");
  await expect(page.getByRole("navigation", { name: "設定" }).getByRole("link", { name: "環境", exact: true })).toHaveCount(0);
  await done();
});

test("浮動訊息：錯誤在右上角、不自動消失、長訊息收合可展開、可關閉；對話框開啟時移到對話框內 (看得到、點得到)，關閉後移回", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/#/environments/web");
  const form = page.getByRole("form", { name: "環境設定" });
  const long = Array.from({ length: 12 }, (_, i) => `第 ${i + 1} 項：registry.example.internal:8443 不在允許的清單`).join("\n");
  await page.route("**/api/environments/save", (r) => r.fulfill({ status: 400, contentType: "application/json", body: JSON.stringify({ error: long }) }));
  await form.getByRole("textbox", { name: "網域", exact: true }).fill("a.example.com");
  await form.getByRole("button", { name: "儲存環境設定" }).click();
  const toasts = page.locator("#toasts");
  const alert = toasts.getByRole("alert");
  await expect(alert).toHaveCount(1);
  // 位置：右上角 (頂端列下方，右邊留 16px)；寬度上限 360px
  // 等進場動畫結束
  await expect.poll(async () => Math.round((await alert.boundingBox())!.y)).toBe(64);
  const box = (await alert.boundingBox())!;
  expect(Math.round(box.x + box.width)).toBe(1280 - 16);
  expect(box.width).toBeLessThanOrEqual(360);
  // 頁面內不再有錯誤列
  await expect(page.locator("main .msgbar")).toHaveCount(0);
  // 長訊息：收合成 3 行，可展開與收合
  const text = alert.locator(".toast-t");
  const lh = await text.evaluate((e) => parseFloat(getComputedStyle(e).lineHeight));
  expect((await text.boundingBox())!.height).toBeLessThanOrEqual(lh * 3 + 1);
  await alert.getByRole("button", { name: "展開" }).click();
  expect((await text.boundingBox())!.height).toBeGreaterThan(lh * 3 + 1);
  await expect(alert.getByRole("button", { name: "收合" })).toHaveAttribute("aria-expanded", "true");
  await alert.getByRole("button", { name: "收合" }).click();
  await expect(alert.getByRole("button", { name: "展開" })).toBeVisible();
  // 錯誤不自動消失 (成功訊息 4 秒)
  await page.waitForTimeout(4500);
  await expect(alert).toBeVisible();
  await expect(alert).not.toHaveClass(/\benter\b/);
  // 對話框開啟：容器移到對話框內，仍在右上角且可以關閉
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "改名" }).click();
  const dlg = page.getByRole("dialog", { name: /改名/ });
  await expect(dlg).toBeVisible();
  expect(await toasts.evaluate((e) => e.parentElement?.tagName)).toBe("DIALOG");
  // 移動容器不重播進場動畫：一開始就在原位
  expect(Math.round((await alert.boundingBox())!.y)).toBe(64);
  // 在對話框之上：點得到 (收合鈕)
  await alert.getByRole("button", { name: "展開" }).click();
  await alert.getByRole("button", { name: "收合" }).click();
  await expect(dlg).toBeVisible();
  await dlg.getByRole("button", { name: "取消" }).click();
  await expect(dlg).toHaveCount(0);
  expect(await toasts.evaluate((e) => e.parentElement === document.body)).toBe(true);
  // 關閉：清掉這次的錯誤
  await alert.getByRole("button", { name: "關閉" }).click();
  await expect(alert).toHaveCount(0);
  // 再次失敗 (同一則文字) 會重新顯示
  await form.getByRole("button", { name: "儲存環境設定" }).click();
  await expect(alert).toHaveCount(1);
  // 對話框開著時換頁 (對話框卸載)：容器回到 body
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "改名" }).click();
  await expect(page.getByRole("dialog", { name: /改名/ })).toBeVisible();
  await page.evaluate(() => (location.hash = "#/tasks"));
  // 表單改過還沒儲存：換頁前確認
  await page.getByRole("dialog", { name: "離開這一頁" }).getByRole("button", { name: "放棄變更" }).click();
  await expect(page).toHaveURL(/#\/tasks$/);
  // 對話框在換頁的 render 之後才關閉
  await expect.poll(() => page.evaluate(() => document.getElementById("toasts")?.parentElement === document.body)).toBe(true);
  await done();
});

test("Claude 設定：卡片預覽、整頁編輯 (CLAUDE.md 直接儲存；settings.json 高風險的欄位要確認，取消不寫入，確認後帶 confirmed 再送)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/settings/claude");
  const card = page.getByRole("region", { name: "CLAUDE.md" });
  await expect(card.locator("pre")).toContainText("使用台灣繁體中文");
  // 說明放在 ⓘ：每張卡片的標題旁
  await expect(page.locator(".side-main .set-info-tip").first()).toContainText("新的 session 立即生效");
  await card.getByRole("link", { name: "編輯 CLAUDE.md" }).click();
  await expect(page).toHaveURL(/#\/settings\/claude\/memory$/);
  const crumb = page.getByRole("navigation", { name: "位置" });
  await expect(crumb.getByRole("link")).toHaveText(["設定", "Claude"]);
  await expect(crumb.getByRole("link", { name: "Claude" })).toHaveAttribute("href", "#/settings/claude");
  await expect(page.locator("main h1")).toHaveText("CLAUDE.md");
  const bar = page.getByRole("toolbar", { name: "操作" });
  await expect(bar.getByRole("button", { name: "儲存" })).toBeDisabled();
  const memory = page.getByRole("textbox", { name: "CLAUDE.md" });
  // 大的編輯區
  expect((await memory.boundingBox())!.height).toBeGreaterThan(300);
  await memory.fill("# 規則\n\n- 一律寫測試");
  await bar.getByRole("button", { name: "儲存" }).click();
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已儲存 CLAUDE.md" })).toContainText("新的 session 立即生效");
  await expect(bar.getByRole("button", { name: "儲存" })).toBeDisabled();
  // 取消回到設定 → Claude
  await bar.getByRole("button", { name: "取消" }).click();
  await expect(page).toHaveURL(/#\/settings\/claude$/);
  await expect(card.locator("pre")).toContainText("一律寫測試");

  await page.goto("/#/settings/claude/settings");
  const settings = page.getByRole("textbox", { name: "settings.json" });
  await expect(settings).toHaveValue(/Bash\(curl:\*\)/);
  const before = await settings.inputValue();
  await settings.fill("[1, 2");
  await bar.getByRole("button", { name: "儲存" }).click();
  await expect(page.locator("main")).toContainText("不是有效的 JSON");
  const risky = '{\n  "permissions": { "allow": ["Bash(*)"] },\n  "hooks": { "Stop": [] }\n}';
  await settings.fill(risky);
  const first = page.waitForRequest((r) => r.url().endsWith("/api/settings/claude/save"));
  await bar.getByRole("button", { name: "儲存" }).click();
  expect((await first).postDataJSON()).toEqual({ file: "settings", text: risky });
  const dlg = page.getByRole("dialog", { name: "確認高風險的變更" });
  await expect(dlg).toContainText("hooks、permissions");
  await dlg.getByRole("button", { name: "取消" }).click();
  // 復原草稿：有未儲存的修改時重新整理會被瀏覽器提醒
  await settings.fill(before);
  await page.reload();
  await expect(settings).toHaveValue(/Bash\(curl:\*\)/);
  await settings.fill(risky);
  await bar.getByRole("button", { name: "儲存" }).click();
  const second = page.waitForRequest((r) => r.url().endsWith("/api/settings/claude/save"));
  await dlg.getByRole("button", { name: "確認儲存" }).click();
  expect((await second).postDataJSON()).toEqual({ file: "settings", text: risky, confirmed: true });
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已儲存 settings.json" })).toBeVisible();
  await page.reload();
  await expect(settings).toHaveValue(risky);
  await done();
});

test("Mirror：表格 (專案 id、專案、大小、最後 fetch 的本地時間、repo 數)；使用中的不能刪除，刪除要確認", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/settings/mirror");
  const rows = page.locator("table.grid tbody tr");
  await expect(rows).toHaveCount(2);
  await expect(rows.first().locator("td")).toHaveText(["7", "group/app", "52.3 MiB", /^(剛剛|\d+ (分|小時)前|\d{4}-\d{2}-\d{2})$/, "3", "刪除"], { useInnerText: true });
  await expect(rows.first().locator("td").nth(3).locator("[title]")).toHaveAttribute("title", /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/);
  await expect(rows.nth(1).locator("td")).toHaveText(["12", "—", "900 KiB", "—", "0", "刪除"], { useInnerText: true });
  // 有 repo 使用中：停用
  await expect(page.getByRole("button", { name: "刪除 group/app 的 mirror" })).toBeDisabled();
  // 取消不送出；確認後刪除
  await page.getByRole("button", { name: "刪除 #12 的 mirror" }).click();
  const dlg = page.getByRole("dialog", { name: "刪除 mirror" });
  await expect(dlg.locator(".risk-facts dd")).toHaveText(["900 KiB", "下次 clone 或 checkout 這個專案時重新下載"]);
  await dlg.getByRole("button", { name: "取消" }).click();
  await expect(rows).toHaveCount(2);
  await page.getByRole("button", { name: "刪除 #12 的 mirror" }).click();
  const del = page.waitForRequest((r) => r.url().endsWith("/api/mirrors/delete"));
  await dlg.getByRole("button", { name: "刪除" }).click();
  expect((await del).postDataJSON()).toEqual({ project_id: 12 });
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已刪除 #12 的 mirror" })).toBeVisible();
  await expect(rows).toHaveCount(1);
  await page.request.get("/__e2e/reset");
  await done();
});

test("轉送 (Environment 頁)：listen 的 port、暫時轉送 (警示、分鐘數與主機 port)、永久轉送 (確認)、連結、期間、尚未開始、停止 (永久要確認從設定移除)；1024 以下的容器 port 只能以其他主機 port 暫時轉送", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/environments");
  const def = page.getByRole("region", { name: "環境 default" });
  const ports = def.getByRole("table", { name: "default 的 port" }).locator("tbody tr");
  const active = def.getByRole("table", { name: "default 的轉送" }).locator("tbody tr");
  await expect(ports).toHaveCount(2);
  await expect(def.getByRole("button", { name: "轉送 default 的 80", exact: true })).toBeEnabled();
  const fwd = async (kind: string) => {
    await def.getByRole("button", { name: "轉送 default 的 5173", exact: true }).click();
    await page.getByRole("menuitem", { name: `${kind} default 的 5173` }).click();
  };
  await expect(active).toHaveText(["沒有轉送"]);
  // web：容器停止中的永久轉送 → 尚未開始
  const web = page.getByRole("region", { name: "環境 web" });
  await expect(web.getByRole("table", { name: "web 的 port" })).toContainText("容器沒在執行");
  const webFwd = web.getByRole("table", { name: "web 的轉送" }).locator("tbody tr");
  await expect(webFwd).toHaveCount(1);
  await expect(webFwd).toContainText("永久");
  // 容器沒在執行：等待容器 (容器在執行時為 port 被占用)
  await expect(webFwd.locator(".chip.warn")).toHaveText("等待容器");
  await expect(webFwd.getByRole("img", { name: "容器沒在執行：容器啟動後開始轉送；每 30 秒重試" })).toBeVisible();

  // 暫時轉送
  await fwd("暫時轉送");
  let dlg = page.getByRole("dialog", { name: "暫時轉送 default 的 5173" });
  await expect(dlg.locator(".lz-warn")).toHaveText("Agent 的網頁會在你的瀏覽器執行，不受 egress 白名單限制。");
  await expect(dlg.locator(".risk-facts")).toContainText("期間到期後自動停止");
  await expect(dlg).toContainText("分鐘 (1–480)");
  await dlg.getByLabel("分鐘").fill("481");
  await dlg.getByRole("button", { name: "確認轉送" }).click();
  await expect(dlg).toContainText("1 到 480 分鐘");
  await dlg.getByLabel("分鐘").fill("60");
  // HTTPS 名稱：預設不勾 (http)；勾了先填 Environment 的名稱，不用選主機的 port；不合格的名稱不送出
  await expect(dlg.getByRole("checkbox", { name: "用 HTTPS 開啟" })).not.toBeChecked();
  await expect(dlg.locator("[name=https]")).toHaveCount(0);
  await expect(dlg.locator(".risk-facts")).toContainText("→ http://127.0.0.1:5173");
  await dlg.getByRole("checkbox", { name: "用 HTTPS 開啟" }).check();
  await expect(dlg.locator("[name=https]")).toHaveValue("default");
  await expect(dlg.getByLabel("主機 port")).toHaveCount(0);
  await expect(dlg.locator(".risk-facts")).toContainText("default 的 port 5173 → https://default.localhost:1782");
  await dlg.locator("[name=https]").fill("My App");
  await dlg.getByRole("button", { name: "確認轉送" }).click();
  await expect(dlg).toContainText("1 到 63 個字元");
  // 取消勾選：用主機的 port。預設同容器的 port；別的轉送占用的主機 port (web 的 8080) 由 core 拒絕
  await dlg.getByRole("checkbox", { name: "用 HTTPS 開啟" }).uncheck();
  await expect(dlg.locator(".risk-facts")).toContainText("→ http://127.0.0.1:5173");
  await expect(dlg.getByLabel("主機 port")).toHaveValue("5173");
  await dlg.getByLabel("主機 port").fill("80");
  await dlg.getByRole("button", { name: "確認轉送" }).click();
  await expect(dlg).toContainText("1024 到 65535");
  await dlg.getByLabel("主機 port").fill("8080");
  await dlg.getByRole("button", { name: "確認轉送" }).click();
  await expect(dlg.getByRole("alert")).toContainText("主機的 port 8080 已在轉送");
  await dlg.getByLabel("主機 port").fill("5173");
  let start = page.waitForRequest((r) => r.url().endsWith("/api/forwards/start"));
  await dlg.getByRole("button", { name: "確認轉送" }).click();
  expect((await start).postDataJSON()).toEqual({ environment: "default", port: 5173, minutes: 60, permanent: false });
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已轉送到 http://127.0.0.1:5173" })).toBeVisible();
  await expect(active).toHaveCount(1);
  const link = active.getByRole("link", { name: "http://127.0.0.1:5173" });
  await expect(link).toHaveAttribute("href", "http://127.0.0.1:5173");
  await expect(link).toHaveAttribute("target", "_blank");
  await expect(link).toHaveAttribute("rel", "noopener noreferrer");
  await expect(active).toContainText(/剩餘 (59|60) 分/);
  await expect(active).toContainText("轉送中");
  await expect(ports.filter({ hasText: "5173" })).toContainText("轉送中");
  // 暫時轉送的停止不用確認；停止以 (Environment, 主機 port) 指定
  let stop = page.waitForRequest((r) => r.url().endsWith("/api/forwards/stop"));
  await active.getByRole("button", { name: "停止轉送 5173" }).click();
  expect((await stop).postDataJSON()).toEqual({ port: 5173, environment: "default" });
  await expect(active).toHaveText(["沒有轉送"]);

  // 1024 以下的容器 port：永久轉送不行，暫時轉送要指定 1024 以上的主機 port
  await def.getByRole("button", { name: "轉送 default 的 80", exact: true }).click();
  await expect(page.getByRole("menuitem", { name: "永久轉送 default 的 80" })).toBeDisabled();
  await page.getByRole("menuitem", { name: "暫時轉送 default 的 80" }).click();
  dlg = page.getByRole("dialog", { name: "暫時轉送 default 的 80" });
  await expect(dlg.getByLabel("主機 port")).toHaveValue("");
  await dlg.getByRole("button", { name: "確認轉送" }).click();
  await expect(dlg).toContainText("1024 到 65535");
  await dlg.getByLabel("主機 port").fill("8000");
  start = page.waitForRequest((r) => r.url().endsWith("/api/forwards/start"));
  await dlg.getByRole("button", { name: "確認轉送" }).click();
  expect((await start).postDataJSON()).toEqual({ environment: "default", port: 80, host_port: 8000, minutes: 30, permanent: false });
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已轉送到 http://127.0.0.1:8000" })).toBeVisible();
  await expect(active).toHaveCount(1);
  await expect(active.getByRole("link", { name: "http://127.0.0.1:8000" })).toHaveAttribute("href", "http://127.0.0.1:8000");
  await expect(active.locator("td").nth(1)).toHaveText("80");
  await expect(ports.filter({ hasText: "nginx" })).toContainText("轉送中");
  stop = page.waitForRequest((r) => r.url().endsWith("/api/forwards/stop"));
  await active.getByRole("button", { name: "停止轉送 8000" }).click();
  expect((await stop).postDataJSON()).toEqual({ port: 8000, environment: "default" });
  await expect(active).toHaveText(["沒有轉送"]);

  // 永久轉送：確認 (取消不送出)
  await fwd("永久轉送");
  dlg = page.getByRole("dialog", { name: "永久轉送" });
  await expect(dlg.locator(".lz-warn")).toContainText("重啟後仍會轉送");
  await expect(dlg.locator(".risk-facts")).toContainText("寫進設定，直到你停止");
  await dlg.getByRole("button", { name: "取消" }).click();
  await expect(active).toHaveText(["沒有轉送"]);
  await fwd("永久轉送");
  await expect(dlg.getByLabel("主機 port")).toHaveCount(0);
  start = page.waitForRequest((r) => r.url().endsWith("/api/forwards/start"));
  await dlg.getByRole("button", { name: "確認永久轉送" }).click();
  expect((await start).postDataJSON()).toEqual({ environment: "default", port: 5173, minutes: 480, permanent: true });
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已永久轉送到 http://127.0.0.1:5173" })).toBeVisible();
  await expect(active).toHaveCount(1);
  await expect(active.locator("td").nth(2)).toHaveText("永久");
  // 寫進設定 (Environment 的 forwards)
  const forwardsOf = async (name: string) => ((await (await page.request.get("/__e2e/lists")).json()) as { environments: { name: string; forwards: number[] }[] }).environments.find((e) => e.name === name)?.forwards;
  expect(await forwardsOf("default")).toEqual([5173]);
  // 停止永久轉送：確認「從設定移除」
  await active.getByRole("button", { name: "停止轉送 5173" }).click();
  const stopDlg = page.getByRole("dialog", { name: "停止永久轉送" });
  await expect(stopDlg).toContainText("從設定移除");
  await stopDlg.getByRole("button", { name: "取消" }).click();
  await expect(active).toHaveCount(1);
  await active.getByRole("button", { name: "停止轉送 5173" }).click();
  stop = page.waitForRequest((r) => r.url().endsWith("/api/forwards/stop"));
  await stopDlg.getByRole("button", { name: "停止並從設定移除" }).click();
  expect((await stop).postDataJSON()).toEqual({ port: 5173, environment: "default", permanent: true });
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已停止轉送 5173 並從設定移除" })).toBeVisible();
  await expect(active).toHaveText(["沒有轉送"]);
  expect(await forwardsOf("default")).toEqual([]);
  await expect(def.getByRole("button", { name: "轉送 default 的 5173", exact: true })).toBeEnabled();

  // HTTPS：永久與暫時各一個；同名由 core 拒絕並顯示在欄位下
  await fwd("永久轉送");
  await dlg.getByRole("checkbox", { name: "用 HTTPS 開啟" }).check();
  start = page.waitForRequest((r) => r.url().endsWith("/api/forwards/start"));
  await dlg.getByRole("button", { name: "確認永久轉送" }).click();
  expect((await start).postDataJSON()).toEqual({ environment: "default", port: 5173, minutes: 480, permanent: true, https: "default" });
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已永久轉送到 https://default.localhost:1782" })).toBeVisible();
  await expect(active.getByRole("link", { name: "https://default.localhost:1782" })).toHaveAttribute("rel", "noopener noreferrer");
  await def.getByRole("button", { name: "轉送 default 的 80", exact: true }).click();
  await page.getByRole("menuitem", { name: "暫時轉送 default 的 80" }).click();
  dlg = page.getByRole("dialog", { name: "暫時轉送 default 的 80" });
  // 名稱已被使用：不先填，空白不送出
  await dlg.getByRole("checkbox", { name: "用 HTTPS 開啟" }).check();
  await expect(dlg.locator("[name=https]")).toHaveValue("");
  await dlg.getByRole("button", { name: "確認轉送" }).click();
  await expect(dlg).toContainText("1 到 63 個字元");
  await dlg.locator("[name=https]").fill("default");
  await dlg.getByRole("button", { name: "確認轉送" }).click();
  await expect(dlg.getByRole("alert")).toContainText("default.localhost 已由 default 的 port 5173 使用，請換一個名稱");
  await dlg.locator("[name=https]").fill("api");
  await dlg.getByRole("button", { name: "確認轉送" }).click();
  await expect(active).toHaveCount(2);
  // 兩個的主機 port 相同：以名稱停止，只停止那一個
  stop = page.waitForRequest((r) => r.url().endsWith("/api/forwards/stop"));
  await active.getByRole("button", { name: "停止轉送 api.localhost" }).click();
  expect((await stop).postDataJSON()).toEqual({ port: 1782, environment: "default", https: "api" });
  await expect(active).toHaveCount(1);
  await active.getByRole("button", { name: "停止轉送 default.localhost" }).click();
  stop = page.waitForRequest((r) => r.url().endsWith("/api/forwards/stop"));
  await stopDlg.getByRole("button", { name: "停止並從設定移除" }).click();
  expect((await stop).postDataJSON()).toEqual({ port: 1782, environment: "default", https: "default", permanent: true });
  await expect(active).toHaveText(["沒有轉送"]);
  await done();
});

test("任務：agent 的提問顯示在清單與詳細，回答後消失；由 Issue 建立任務、不指定 Agent", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/tasks");
  const row = page.locator("table.grid tbody tr").filter({ hasText: "整理 roadmap" });
  await expect(row).toContainText("等待回答");
  await row.getByRole("link", { name: "整理 roadmap" }).click();
  const blade = page.getByRole("complementary", { name: "詳細" });
  const q = blade.getByRole("region", { name: "等待回答" });
  await expect(q).toContainText("要放進 Q1 嗎？");
  await q.getByRole("button", { name: "回答" }).click();
  await expect(q).toContainText("請輸入回答");
  await q.getByLabel("回答").fill("放進 Q1");
  const ans = page.waitForRequest((r) => r.url().endsWith("/api/tasks/answer"));
  await q.getByRole("button", { name: "回答" }).click();
  expect((await ans).postDataJSON()).toEqual({ question_id: 3, text: "放進 Q1" });
  await expect(page.getByRole("status")).toContainText("已回答提問 #3");
  await expect(row).not.toContainText("等待回答");

  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "由 MR 或 Issue 建立" }).click();
  const dlg = page.getByRole("dialog", { name: "由 MR 或 Issue 建立任務" });
  await page.getByRole("combobox", { name: "類型", exact: true }).click();
  await page.getByRole("option", { name: "Issue", exact: true }).click();
  await dlg.getByLabel("專案").fill("group/app");
  await dlg.getByLabel("Issue (iid)").fill("8");
  const req = page.waitForRequest((r) => r.url().endsWith("/api/tasks/mr"));
  await dlg.getByRole("button", { name: "建立任務" }).click();
  expect((await req).postDataJSON()).toEqual({ kind: "issue", project: "group/app", iid: 8, body: "" });
  await expect(page.locator("table.grid tbody tr").filter({ hasText: "Issue #8 (group/app)" })).toHaveCount(1);

  // 貼上網址：辨識類型、專案與 iid；不是 gitlab.url 之下的網址拒絕
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "由 MR 或 Issue 建立" }).click();
  const paste = page.getByRole("dialog", { name: "由 MR 或 Issue 建立任務" });
  await paste.getByLabel("專案").fill("https://evil.example/group/app/-/issues/9");
  await expect(paste).toContainText("只接受 https://gitlab.example.com 的網址");
  const blocked = page.waitForRequest((r) => r.url().endsWith("/api/tasks/mr"), { timeout: 500 }).catch(() => null);
  await paste.getByRole("button", { name: "建立任務" }).click();
  expect(await blocked).toBeNull();
  await paste.getByLabel("專案").fill("https://gitlab.example.com/group/sub/app/-/issues/9#note_1");
  await expect(paste.getByLabel("專案")).toHaveValue("group/sub/app");
  await expect(paste.getByLabel("Issue (iid)")).toHaveValue("9");
  await paste.getByLabel("專案").fill("https://gitlab.example.com/group/app/-/merge_requests/12/diffs");
  await expect(paste.getByLabel("MR (iid)")).toHaveValue("12");
  const pasted = page.waitForRequest((r) => r.url().endsWith("/api/tasks/mr"));
  await paste.getByRole("button", { name: "建立任務" }).click();
  expect((await pasted).postDataJSON()).toEqual({ kind: "mr", project: "group/app", iid: 12, body: "" });
  await done();
});

test("任務：指定 MR 給 Agent (檢查、伺服器錯誤、建立)、claim 中的任務轉移、完成的 MR review 建立 amend 任務 (帶入專案、iid 與結果)", async ({ page }) => {
  const done = await guard(page);
  await page.request.get("/__e2e/queue?agents=reviewer");
  await login(page);
  await page.goto("/#/tasks");
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "由 MR 或 Issue 建立" }).click();
  let dlg = page.getByRole("dialog", { name: "由 MR 或 Issue 建立任務" });
  await dlg.getByRole("button", { name: "建立任務" }).click();
  await expect(dlg).toContainText("專案 id 或 group/project");
  await expect(dlg).toContainText("需為正整數");
  await dlg.getByLabel("專案").fill("missing/project");
  await dlg.getByLabel("MR (iid)").fill("3");
  await dlg.getByRole("button", { name: "建立任務" }).click();
  await expect(dlg.getByRole("alert")).toContainText("not found in missing/project");
  await dlg.getByLabel("專案").fill("group/app");
  await page.getByRole("combobox", { name: "Agent", exact: true }).click();
  await page.getByRole("option", { name: "reviewer", exact: true }).click();
  await dlg.getByLabel(/^內容/).fill("請修正 lint");
  const mr = page.waitForRequest((r) => r.url().endsWith("/api/tasks/mr"));
  await dlg.getByRole("button", { name: "建立任務" }).click();
  expect((await mr).postDataJSON()).toEqual({ kind: "mr", project: "group/app", iid: 3, agent: "reviewer", body: "請修正 lint" });
  await expect(dlg).toBeHidden();
  await expect(page.getByRole("status")).toContainText(/已建立任務 #\d+/);
  await expect(page.locator("table.grid tbody tr").filter({ hasText: "MR !3 amend (group/app)" })).toHaveCount(1);

  // claim 中的任務：轉移給另一個 Agent (只列開著任務佇列的：reviewer 沒開)
  await page.request.get("/__e2e/queue?agents=reviewer&off=1");
  await page.reload();
  await page.getByRole("link", { name: "MR !34 review: 修正登入流程" }).click();
  const blade = page.getByRole("complementary", { name: "詳細" });
  await page.getByRole("combobox", { name: "轉移給", exact: true }).click();
  await expect(page.getByRole("listbox").getByRole("option")).toHaveText(["auto-1"]);
  await page.getByRole("option", { name: "auto-1", exact: true }).click();
  const transfer = page.waitForRequest((r) => r.url().endsWith("/api/tasks/transfer"));
  await blade.getByRole("button", { name: "轉移", exact: true }).click();
  expect((await transfer).postDataJSON()).toEqual({ id: 12, to: "auto-1" });
  await expect(page.getByRole("status")).toHaveText("已把任務 12 轉給 auto-1");
  await expect(blade.locator(".kv")).toContainText("auto-1");

  // 完成的 MR review：amend 任務帶入專案、iid 與 review 的結果
  await page.getByRole("combobox", { name: "狀態" }).click();
  await page.getByRole("option", { name: "全部", exact: true }).click();
  await page.getByRole("link", { name: "MR !41 review: 新增匯出功能" }).click();
  await expect(blade.getByRole("button", { name: "轉移", exact: true })).toHaveCount(0);
  await blade.getByRole("button", { name: "建立 amend 任務" }).click();
  dlg = page.getByRole("dialog", { name: "由 MR 或 Issue 建立任務" });
  await expect(dlg.getByLabel("專案")).toHaveValue("group/app");
  await expect(dlg.getByLabel("MR (iid)")).toHaveValue("41");
  await expect(dlg.getByLabel(/^內容/)).toHaveValue("依 review 的結果修改這個 MR：\n\n需要修改：\n- 匯出檔名要含日期\n- 補上測試");
  await dlg.getByRole("button", { name: "取消" }).click();
  // 不是 MR 的完成任務：沒有 amend
  await page.getByRole("link", { name: "已完成的任務" }).click();
  await expect(blade.getByRole("heading", { level: 2 })).toHaveText("已完成的任務");
  await expect(blade.getByRole("button", { name: "建立 amend 任務" })).toHaveCount(0);
  await done();
});

test("稽核：GitLab 操作 (agent 的 tool 結果與原因、API 呼叫的狀態碼；錯誤與 ≥ 400 以紅色標示)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/audit/host");
  const req = page.waitForRequest((r) => /\/api\/audit\/host\?.*&category=gitlab&/.test(r.url()));
  await choose(page, "類別", "GitLab 操作");
  await req;
  const rows = page.locator("table.grid tbody tr:not(.au-day)");
  await expect(rows).toHaveCount(6);
  const ok = rows.nth(0);
  await expect(ok.locator("td").nth(2)).toHaveText("GitLab 操作");
  await expect(ok).toContainText("成功");
  await expect(ok).toContainText("main · comment · 任務 #12 · group/app !34");
  await expect(ok).toContainText("1 comment");
  await expect(ok.locator(".c-bad")).toHaveCount(0);
  // 沒有值的欄位 (null) 不顯示；Issue 用 # 編號
  await expect(ok).not.toContainText("null");
  await expect(rows.nth(2)).toContainText("main · comment · group/app #9");
  await expect(rows.nth(2)).not.toContainText("null");
  const err = rows.nth(1);
  await expect(err.locator(".c-bad .bad-t")).toHaveText("錯誤");
  await expect(err.locator(".au-gl-why")).toHaveText("原因：branch is protected <img src=x onerror=alert(1)> \u202egnp.exe\u200b尾".replace(/[\u202e\u200b]/g, "�"));
  expect(await page.locator("main img").count()).toBe(0);
  await expect(rows.nth(2)).toContainText("待核准");
  await expect(rows.nth(2)).toContainText("原因：needs approval");
  // API 呼叫：200 一般、403 紅色
  await expect(rows.nth(3).locator("td").nth(2)).toHaveText("GitLab API");
  await expect(rows.nth(3)).toContainText("GET /api/v4/projects/7/merge_requests/34");
  await expect(rows.nth(3)).toContainText("84 ms");
  await expect(rows.nth(3).locator(".c-bad")).toHaveCount(0);
  await expect(rows.nth(4).locator(".c-bad .bad-t")).toHaveText("403");
  await expect(rows.nth(5)).toContainText("超過上限，略過 12 筆 API 紀錄");
  // 清空關鍵字：不必按 Enter 就回到未篩選
  const kw = page.getByRole("searchbox", { name: "關鍵字" });
  const hit = page.waitForRequest((r) => /[?&]q=push&/.test(r.url()));
  await kw.fill("push");
  await kw.press("Enter");
  await hit;
  const cleared = page.waitForRequest((r) => /\/api\/audit\/host\?.*&q=&/.test(r.url()));
  await kw.fill("");
  await cleared;
  // 預設的「變更與登入」不含 GitLab 操作
  await choose(page, "類別", "變更與登入");
  await expect(page.locator("table.grid tbody")).not.toContainText("GitLab 操作");
  await done();
});

test("總覽的任務面板：Esc 關閉並把焦點還給卡片、找不到的任務顯示訊息並可關閉", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/board");
  // 舊的看板網址導到總覽
  await expect(page.getByRole("region", { name: "處理序列" })).toBeVisible();
  const link = page.getByRole("region", { name: "處理序列" }).getByRole("link", { name: /^#16/ });
  await link.click();
  await expect(page).toHaveURL(/#\/\?task=16$/);
  await expect(page.locator("aside")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page).toHaveURL(/#\/$/);
  await expect(link).toBeFocused();
  await page.goto("/#/?task=999");
  const blade = page.locator("aside");
  await expect(blade).toContainText("找不到任務 #999");
  await blade.getByRole("button", { name: "關閉" }).click();
  await expect(page).toHaveURL(/#\/$/);
  await done();
});

test("總覽的處理序列與完成序列：狀態列、需要處理的在前 (就地處理；等待中接在最後)、最近完成", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  // 看板已併入總覽：導覽沒有看板
  await expect(page.getByRole("navigation", { name: "主要" }).getByRole("link", { name: "看板" })).toHaveCount(0);
  // 狀態在頂列 (每一項是連結)
  const states = page.getByRole("banner").getByRole("list", { name: "狀態" });
  await expect(states.getByRole("link")).toHaveCount(5);
  expect(await states.getByRole("link").evaluateAll((els) => els.map((e) => e.getAttribute("aria-label")))).toEqual([expect.stringMatching(/^等待中 \d+$/), "處理中 1", "待核准 1", expect.stringMatching(/^今天完成 \d+$/), expect.stringMatching(/^今天失敗 \d+$/)]);
  // 每張卡片的狀態都在卡片頭右側 (待核准、卡住、處理中)
  await expect(page.getByRole("region", { name: "處理序列" }).locator("article header .bd-tk-t")).toHaveText(["待核准", /^卡住/, /^處理中 \d+ 分/]);
  await expect(states.getByRole("link", { name: /待核准/ })).toHaveClass(/\bhot\b/);
  const run = page.getByRole("region", { name: "處理序列" });
  const cards = run.getByRole("article");
  // 需要處理的在前：待核准 (沒有對應執行)、卡住，再來是執行中；等待中的任務用縮小版列在下方
  await expect(cards).toHaveCount(3);
  await expect(cards.nth(0)).toContainText("核准");
  await expect(cards.nth(1)).toContainText("卡住");
  await expect(cards.nth(2).getByRole("link", { name: /^#16/ })).toHaveAttribute("href", "#/?task=16");
  // 來源、時間、最新動作、用量
  await expect(cards.nth(2).getByRole("link", { name: "team/app!34" })).toHaveAttribute("href", "https://gitlab.example.com/team/app/-/merge_requests/34");
  // 時間、tool、token 用圖示代替文字 (滑過與螢幕閱讀器讀出名稱)；tool 的失敗以 ! 提示
  await expect(cards.nth(2).getByRole("img", { name: "開始" })).toBeVisible();
  await expect(cards.nth(2).getByRole("img", { name: "剩餘" })).toBeVisible();
  // 來源、開始、剩餘同一列；最新動作的時間緊接在 tool 後面；用量貼齊卡片底
  await expect(cards.nth(2).locator(".bd-meta").first()).toContainText("team/app!34");
  await expect(cards.nth(2).locator(".bd-meta").first()).toContainText(/剩 \d+ 分/);
  const bottom = async (l: ReturnType<typeof page.locator>) => { const b = (await l.boundingBox())!; return b.y + b.height; };
  expect(Math.abs((await bottom(cards.nth(2).locator(".bd-usage"))) - (await bottom(cards.nth(2))))).toBeLessThan(2);
  await expect(cards.nth(2).getByRole("img", { name: "最新動作" })).toBeVisible();
  await expect(cards.nth(2)).toContainText("Bash");
  await expect(cards.nth(2).locator(".bd-meta").filter({ has: page.getByRole("img", { name: /^tool 次數/ }) })).toContainText("12");
  await expect(cards.nth(2).getByRole("img", { name: "1 次失敗" })).toBeVisible();
  await expect(cards.nth(2)).toContainText("12.3k / 2.1k");
  await expect(cards.nth(2).getByRole("img", { name: "MR" })).toBeVisible();
  // 卡住、高風險：說明在 ! 的 tooltip，不直接寫在卡片上
  await expect(cards.nth(1)).not.toContainText("沒有 session");
  await expect(cards.nth(1).getByRole("img", { name: /沒有執行中的 session/ })).toBeVisible();
  await expect(cards.nth(0).getByRole("img", { name: /^高風險/ })).toBeVisible();
  // 不需要處理的卡片沒有動作按鈕 (只有 Agent 名稱可點)
  await expect(cards.nth(2).getByRole("button")).toHaveText(["auto-1-1"]);
  await expect(cards.nth(2).locator("footer")).toHaveCount(0);
  await expect(cards.nth(2)).toContainText("處理中");
  // 計時條為原生 progress (報讀百分比)；沒有計時的卡片沒有 progressbar；標題是卡片的 heading
  await expect(cards.nth(2).getByRole("progressbar", { name: "已用的執行時間 (相對上限)" })).toHaveJSProperty("max", 100);
  await expect(cards.nth(1).getByRole("progressbar")).toHaveCount(0);
  await expect(cards.nth(2).getByRole("heading", { level: 3 })).toContainText("#16");
  const waiting = run.getByRole("list", { name: "等待中的任務" }).getByRole("listitem");
  await expect(waiting).toHaveCount(2);
  await expect(waiting.nth(0).getByRole("link", { name: /^#18/ })).toHaveAttribute("href", "#/?task=18");
  // 已指派、等開始：原因放在 i 裡，不是警示
  await expect(waiting.nth(0).getByRole("img", { name: "已指派，還沒開始" })).toBeVisible();
  await expect(waiting.nth(1)).toContainText("未分派");
  // 縮小版的標題一行省略；滑過 (或鍵盤焦點) 時展開到完整標題
  const chipLink = waiting.nth(0).getByRole("link");
  const capped = await chipLink.evaluate((el) => getComputedStyle(el).maxWidth);
  await chipLink.hover();
  await expect.poll(() => chipLink.evaluate((el) => getComputedStyle(el).maxWidth)).not.toBe(capped);
  // 要你處理才會動的原因：! 圖示，滑過或 focus 看原因
  await expect(waiting.nth(1).getByRole("img", { name: "未指派，等你指派給 Agent" })).toBeVisible();
  // 點 Agent 名稱：在側邊欄看 Agent (不切頁)，可放大到視窗的 50% (存在這個瀏覽器)
  await cards.nth(2).getByRole("button", { name: "auto-1-1" }).click();
  const side = page.getByRole("complementary", { name: "詳細" });
  await expect(side.getByRole("heading", { level: 2 })).toHaveText("auto-1");
  await expect(side).toContainText("環境");
  const narrow = (await side.boundingBox())!.width;
  await side.getByRole("button", { name: "放大側邊欄到視窗的 50%" }).click();
  expect((await side.boundingBox())!.width).toBeGreaterThan(narrow);
  expect(Math.round((await side.boundingBox())!.width)).toBe(Math.round(page.viewportSize()!.width / 2));
  await page.reload();
  await page.getByRole("region", { name: "處理序列" }).getByRole("article").nth(2).getByRole("button", { name: "auto-1-1" }).click();
  await expect(side.getByRole("button", { name: "還原側邊欄寬度" })).toHaveAttribute("aria-pressed", "true");
  await side.getByRole("button", { name: "還原側邊欄寬度" }).click();
  await expect(side.getByRole("link", { name: /開啟 Agent 頁/ })).toHaveAttribute("href", "#/agents/auto-1");
  // Esc 關閉側邊欄
  await page.keyboard.press("Escape");
  await expect(side).toHaveCount(0);
  // Agent 的第幾個執行，滑過看 session
  await expect(cards.nth(2).getByTitle("auto-1 · session 3f9a2c71d04be58e")).toHaveText("auto-1-1");
  const recent = page.getByRole("region", { name: "完成序列" });
  // 完成、失敗與多久以前在卡片頭；失敗不加紅框 (紅框只給要處理的卡片)
  await expect(recent.locator("article header .bd-tk-t")).toHaveText([/^完成 · \d+ 分前$/, /^失敗 · /]);
  await expect(recent.locator("article.bad")).toHaveCount(0);
  await expect(recent).toContainText("timeout after 15 minutes");
  // 完成的卡片沒有動作 (只有 Agent 名稱可點)
  await expect(recent.locator(".w-body footer")).toHaveCount(0);
  await expect(recent.getByRole("article", { name: /任務 #9/ })).toContainText("1.5M / 40k");
  await expect(recent.getByRole("article", { name: /任務 #9/ })).toContainText("手動");
  // 最近完成在處理序列下方
  const yRun = (await run.boundingBox())!.y;
  expect((await recent.boundingBox())!.y).toBeGreaterThan(yRun);
  // 點任務：在總覽右側開任務面板，不切到任務頁；關閉後留在總覽
  await recent.getByRole("link", { name: /^#9/ }).click();
  await expect(page).toHaveURL(/#\/\?task=9$/);
  const blade = page.getByRole("complementary", { name: "詳細" });
  await expect(blade).toContainText("已完成的任務");
  await expect(blade).toContainText("LGTM");
  await blade.getByRole("button", { name: /關閉/ }).click();
  await expect(page).toHaveURL(/#\/$/);
  await expect(blade).toHaveCount(0);
  // 卡片的最小寬度 (widget 的齒輪)：存在這個瀏覽器，重新整理後仍在
  await page.getByRole("button", { name: "處理序列 設定" }).click();
  const width = page.getByRole("dialog", { name: "處理序列 設定" }).getByRole("slider", { name: "卡片最小寬度" });
  await width.fill("500");
  await expect(page.getByText("500 px")).toBeVisible();
  await page.reload();
  await page.getByRole("button", { name: "處理序列 設定" }).click();
  await expect(page.getByRole("slider", { name: "卡片最小寬度" })).toHaveValue("500");
  await page.keyboard.press("Escape");
  // 重新整理後不開齒輪，存過的寬度也已套用 (處理序列與完成序列)
  await page.reload();
  await expect(page.getByRole("region", { name: "完成序列" })).toBeVisible();
  const rootVar = (n: string) => page.evaluate((v) => getComputedStyle(document.documentElement).getPropertyValue(v).trim(), n);
  expect(await rootVar("--bd-card-min")).toBe("500px");
  expect(await rootVar("--bd-done-min")).toBe("260px");
  // 摘要只有一行：核准前先看全文，關閉不送出
  await cards.nth(0).getByRole("button", { name: "核准" }).click();
  await expect(page.getByRole("dialog", { name: "看全文後核准" })).toContainText("allow_failure: true");
  await page.keyboard.press("Escape");
  await expect(cards.nth(0).getByRole("button", { name: "核准" })).toBeVisible();
  // 卡住的任務：取消先確認
  await cards.nth(1).getByRole("button", { name: "取消任務" }).click();
  await expect(page.getByRole("dialog", { name: "取消任務" })).toContainText("#15");
  await page.getByRole("dialog").getByRole("button", { name: "取消", exact: true }).click();
  await done();
});

test("Claude 設定：Skill 與 Plugin 從 GitHub 或 GitLab 新增 (先預覽、確認；hook 要輸入來源的 repo) 與移除", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/settings/claude");
  const card = page.getByRole("region", { name: "Skill、Rule 與 Plugin" });
  const rows = card.locator(".cl-items li");
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0)).toContainText("Plugin");
  await expect(rows.nth(0)).toContainText("review-kit");
  await expect(rows.nth(1)).toContainText("pdf");
  await expect(card.getByLabel("加入的指令")).toContainText("uran claude add gitlab:<group>/<project>:main/plugins/<名稱>");
  const sha = "0123456789abcdef0123456789abcdef01234567";
  const dialog = page.getByRole("dialog", { name: "新增 Skill、Rule 或 Plugin" });

  // 前端先檢查格式 (分支名稱、本機路徑)
  await card.getByRole("button", { name: "新增" }).click();
  await dialog.getByLabel("來源", { exact: true }).fill("github:o/r@main/skills/x");
  await dialog.getByRole("button", { name: "取得並預覽" }).click();
  await expect(dialog).toContainText("@ 後要是完整的 40 字元小寫 SHA；分支或 tag 請用 :<分支>");
  await dialog.getByLabel("來源", { exact: true }).fill("~/skills/x");
  await dialog.getByRole("button", { name: "取得並預覽" }).click();
  await expect(dialog).toContainText("來源要是 https:// 網址、github:、gitlab: 或 <plugin>@<marketplace>");

  // GitLab 的 skill：預覽 → 加入
  await dialog.getByLabel("來源", { exact: true }).fill(`gitlab:g/p@${sha}/skills/review`);
  await dialog.getByRole("button", { name: "取得並預覽" }).click();
  await expect(dialog.getByLabel("檔案")).toContainText("skills/review/SKILL.md");
  await dialog.getByRole("button", { name: "加入", exact: true }).click();
  await expect(dialog).toBeHidden();
  await expect(page.getByRole("status").filter({ hasText: "已加入 skills/review" })).toBeVisible();
  await expect(rows).toHaveCount(3);

  // 放了多個 Skill 的資料夾：一次全部加入；有二進位檔時要輸入來源的 repo
  await card.getByRole("button", { name: "新增" }).click();
  await dialog.getByLabel("來源", { exact: true }).fill("github:acme/kit:main/skills");
  await dialog.getByRole("button", { name: "取得並預覽" }).click();
  await expect(dialog).toContainText("有 1 個二進位檔，uran 無法顯示內容");
  await expect(dialog).toContainText("新增 2 個");
  await expect(dialog).toContainText("1 個不屬於任何 Skill 的檔案");
  await expect(dialog.getByLabel("檔案")).toContainText("skills/diag/assets/圖 1.png");
  await expect(dialog.getByRole("button", { name: "加入", exact: true })).toBeDisabled();
  await dialog.getByLabel("輸入 acme/kit 確認").fill("acme/kit");
  await dialog.getByRole("button", { name: "加入", exact: true }).click();
  await expect(page.getByRole("status").filter({ hasText: "已加入 skills/pdf-kit 等 2 個項目" })).toBeVisible();
  await expect(rows).toHaveCount(5);
  for (const n of ["diag", "pdf-kit"]) {
    await rows.filter({ hasText: n }).getByRole("button", { name: /移除/ }).click();
    await page.getByRole("dialog").getByRole("button", { name: "移除", exact: true }).click();
  }
  await expect(rows).toHaveCount(3);

  // 帶 hook 的 plugin：輸入來源的 repo 才能加入 (yes、大小寫不同都不行)
  await card.getByRole("button", { name: "新增" }).click();
  await dialog.getByLabel("來源", { exact: true }).fill(`github:acme/kit@${sha}/plugins/hooked`);
  await dialog.getByRole("button", { name: "取得並預覽" }).click();
  await expect(dialog).toContainText("會在每個 agent 容器內執行程式");
  await expect(dialog).toContainText("plugin 的 hook (hooks/hooks.json)");
  await expect(dialog).toContainText("只在 fork 裡的 commit");
  // 會執行程式的檔案直接顯示內容
  await expect(dialog.getByLabel("plugins/hooked/hooks/hooks.json 的內容")).toContainText("./lint.sh");
  const add = dialog.getByRole("button", { name: "加入", exact: true });
  await expect(add).toBeDisabled();
  for (const wrong of ["yes", "ACME/KIT", "kit", "acme/kit "]) {
    await dialog.getByLabel("輸入 acme/kit 確認").fill(wrong);
    await expect(add).toBeDisabled();
  }
  await expect(add).toBeDisabled();
  await dialog.getByLabel("輸入 acme/kit 確認").fill("acme/kit");
  await add.click();
  await expect(rows).toHaveCount(4);

  // 伺服器的錯誤顯示在對話框內
  await card.getByRole("button", { name: "新增" }).click();
  await dialog.getByLabel("來源", { exact: true }).fill(`gitlab:g/p@${sha}/skills/not-found`);
  await dialog.getByRole("button", { name: "取得並預覽" }).click();
  await expect(dialog).toContainText("no files at this path and commit");
  await dialog.getByRole("button", { name: "取消" }).click();

  // 移除：確認後才送出
  await card.getByRole("button", { name: "移除 skills/review" }).click();
  await page.getByRole("dialog", { name: "移除" }).getByRole("button", { name: "取消" }).click();
  await expect(rows).toHaveCount(4);
  await card.getByRole("button", { name: "移除 skills/review" }).click();
  await page.getByRole("dialog", { name: "移除" }).getByRole("button", { name: "移除" }).click();
  await expect(rows).toHaveCount(3);
  await expect(page.getByRole("status").filter({ hasText: "已移除 skills/review" })).toBeVisible();
  await done();
});

test("Claude 設定：以固定 commit 加入的項目顯示來源，可「換 commit」(預填來源並選取 SHA，取代同一個項目)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/settings/claude");
  const card = page.getByRole("region", { name: "Skill、Rule 與 Plugin" });
  const kit = card.locator(".cl-items li").filter({ hasText: "review-kit" });
  const old = "1".repeat(40);
  const source = `github:acme/review-kit@${old}/plugins/review-kit`;
  // SHA 縮成 8 字元，完整的在 title；本機路徑加入的 (pdf) 沒有來源，也沒有「更新」
  await expect(kit.locator(".cl-src")).toHaveText("github:acme/review-kit@11111111/plugins/review-kit");
  await expect(kit.locator(".cl-src")).toHaveAttribute("title", `來源：${source}`);
  await expect(card.getByRole("button", { name: "換 commit：skills/pdf" })).toHaveCount(0);
  await expect(card.getByRole("button", { name: "更新 plugins/review-kit" })).toHaveCount(0);

  await card.getByRole("button", { name: "換 commit：plugins/review-kit" }).click();
  const dialog = page.getByRole("dialog", { name: "換 commit：plugins/review-kit" });
  const input = dialog.getByLabel("來源", { exact: true });
  await expect(input).toHaveValue(source);
  // 開啟時選取 SHA：直接貼上就換掉
  await expect(input).toBeFocused();
  expect(await input.evaluate((e: HTMLInputElement) => [e.selectionStart, e.selectionEnd])).toEqual([23, 63]);
  // 名稱與種類沿用原本的 (不顯示欄位)
  await expect(dialog.getByLabel("名稱 (選填，預設為路徑的最後一段)")).toHaveCount(0);
  const sha = "abcdef0123456789abcdef0123456789abcdef01";
  const req = page.waitForRequest((r) => r.url().endsWith("/api/settings/claude/add"));
  await page.keyboard.type(sha);
  await expect(input).toHaveValue(`github:acme/review-kit@${sha}/plugins/review-kit`);
  await dialog.getByRole("button", { name: "取得並預覽" }).click();
  expect((await req).postDataJSON()).toEqual({ source: `github:acme/review-kit@${sha}/plugins/review-kit`, kind: "plugin", name: "review-kit" });
  await expect(dialog).toContainText("取代同名的項目");
  await dialog.getByRole("button", { name: "取代", exact: true }).click();
  await expect(dialog).toBeHidden();
  await expect(page.getByRole("status").filter({ hasText: "已更新 plugins/review-kit" })).toBeVisible();
  await expect(kit.locator(".cl-src")).toHaveText("github:acme/review-kit@abcdef01/plugins/review-kit");
  await expect(card.locator(".cl-items li")).toHaveCount(2);

  // 取消後再開「新增」：不帶更新的預設值
  await card.getByRole("button", { name: "換 commit：plugins/review-kit" }).click();
  await dialog.getByRole("button", { name: "取消" }).click();
  await card.getByRole("button", { name: "新增" }).click();
  await expect(page.getByRole("dialog", { name: "新增 Skill、Rule 或 Plugin" }).getByLabel("來源", { exact: true })).toHaveValue("");
  await done();
});

test("Claude 設定：貼網址或分支 (預覽顯示解析出的 commit)、可「更新」重新解析；登錄 marketplace、瀏覽、加入與更新 plugin、移除", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/settings/claude");
  const card = page.getByRole("region", { name: "Skill、Rule 與 Plugin" });
  const rows = card.locator(".cl-items li");
  const dialog = page.getByRole("dialog", { name: "新增 Skill、Rule 或 Plugin" });
  const e40 = "e".repeat(40);
  const d40 = "d".repeat(40);

  // 網址：預覽顯示固定到的 commit；清單顯示追蹤的分支
  await card.getByRole("button", { name: "新增" }).click();
  await dialog.getByLabel("來源", { exact: true }).fill("https://github.com/acme/kit/tree/main/skills/lint");
  await dialog.getByRole("button", { name: "取得並預覽" }).click();
  await expect(dialog).toContainText(`github:acme/kit@${e40}/skills/lint`);
  await dialog.getByRole("button", { name: "加入", exact: true }).click();
  await expect(dialog).toBeHidden();
  const lint = rows.filter({ hasText: "lint" });
  await expect(lint.locator(".cl-src")).toHaveText("github:acme/kit:main/skills/lint");
  await expect(lint.locator(".cl-src")).toHaveAttribute("title", `來源：github:acme/kit@${e40}/skills/lint\n追蹤：github:acme/kit:main/skills/lint`);
  await expect(card.getByRole("button", { name: "換 commit：skills/lint" })).toHaveCount(0);

  // 更新：直接取得預覽 (新的 commit)，取代
  const req = page.waitForRequest((r) => r.url().endsWith("/api/settings/claude/update"));
  await card.getByRole("button", { name: "更新 skills/lint" }).click();
  expect((await req).postDataJSON()).toEqual({ item: "skills/lint" });
  const upd = page.getByRole("dialog", { name: "更新 skills/lint" });
  await expect(upd).toContainText(`@${d40}/skills/lint`);
  await expect(upd).toContainText("取代同名的項目");
  await upd.getByRole("button", { name: "取代", exact: true }).click();
  await expect(upd).toBeHidden();
  await expect(page.getByRole("status").filter({ hasText: "已更新 skills/lint" })).toBeVisible();

  // marketplace：登錄 (錯誤顯示在欄位旁)、瀏覽
  const mk = page.getByRole("region", { name: "Marketplace" });
  await expect(mk).toContainText("尚未登錄");
  const url = mk.getByLabel("登錄 marketplace (repo 網址或 github:<owner>/<repo>:<分支>)");
  await url.fill("http://github.com/acme/market");
  await mk.getByRole("button", { name: "登錄" }).click();
  await expect(mk).toContainText("要是 repo 的 https:// 網址、github: 或 gitlab:");
  await url.fill("https://github.com/acme/nothing");
  await mk.getByRole("button", { name: "登錄" }).click();
  await expect(page.locator("#toasts").getByRole("alert")).toContainText("no .claude-plugin/marketplace.json");
  await url.fill("https://github.com/acme/market");
  await mk.getByRole("button", { name: "登錄" }).click();
  await expect(mk.locator(".cl-items li")).toHaveCount(1);
  await expect(url).toHaveValue("");
  await mk.getByRole("button", { name: "瀏覽 acme" }).click();
  const table = mk.getByRole("region", { name: "acme 的 plugin" });
  await expect(table.locator("tbody tr")).toHaveCount(2);
  await expect(table.locator("tbody tr").nth(1)).toContainText("不支援");
  await expect(table.locator("tbody tr").nth(1).getByRole("button")).toHaveCount(0);

  // 加入：預覽 → 確認；狀態變成已加入
  await table.locator("tbody tr").nth(0).getByRole("button", { name: "加入" }).click();
  const add = page.getByRole("dialog", { name: "加入 kit@acme" });
  await expect(add).toContainText(`github:acme/market@${d40}/plugins/kit`);
  await add.getByRole("button", { name: "加入", exact: true }).click();
  await expect(add).toBeHidden();
  await expect(table.locator("tbody tr").nth(0)).toContainText("已加入");
  await expect(rows.filter({ hasText: "kit@acme" })).toHaveCount(1);

  // 別的項目更新後 commit 換了：marketplace 的 kit 顯示有新版本，更新
  await card.getByRole("button", { name: "更新 skills/lint" }).click();
  await upd.getByRole("button", { name: "取代", exact: true }).click();
  await expect(table.locator("tbody tr").nth(0)).toContainText("有新版本");
  await table.locator("tbody tr").nth(0).getByRole("button", { name: "更新" }).click();
  const kitUpd = page.getByRole("dialog", { name: "更新 plugins/kit" });
  await kitUpd.getByRole("button", { name: "取代", exact: true }).click();
  await expect(kitUpd).toBeHidden();
  await expect(table.locator("tbody tr").nth(0)).toContainText("已加入");

  // 移除 marketplace：確認後才送出，已加入的 plugin 保留
  await mk.getByRole("button", { name: "移除 marketplace acme" }).click();
  await page.getByRole("dialog", { name: "移除" }).getByRole("button", { name: "移除" }).click();
  await expect(mk).toContainText("尚未登錄");
  await expect(table).toHaveCount(0);
  await expect(rows.filter({ hasText: "kit@acme" })).toHaveCount(1);
  await done();
});

test("總覽的自訂：隱藏、加回、大小、排序存在這個瀏覽器；時間範圍；誘餌檔的鎖可解除；頂端列的配額與配額提醒；網路的一鍵允許", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  // 頁首右邊的配額：5 小時、每週兩個圓餅，中間為百分比，顏色為級數 (門檻同總覽：70%、85%)；5h、7d 與重置時間在 hover 的提示
  // 兩個圓餅各自一顆按鈕 (同旁邊的圖示大小)，各自的提示
  const quota = page.getByRole("banner").locator(".hdr-quota");
  await expect(quota).toHaveCount(2);
  await expect(quota.nth(0)).toHaveAttribute("aria-label", "訂閱配額 5h 42%");
  await expect(quota.nth(1)).toHaveAttribute("aria-label", "訂閱配額 7d 87%");
  await expect(quota.locator(".donut text")).toHaveText(["42%", "87%"]);
  await expect(quota.nth(0)).not.toContainText("5h");
  await expect(quota.locator(".donut").nth(0)).toHaveClass(/ok/);
  await expect(quota.locator(".donut").nth(1)).toHaveClass(/bad/);
  const box = await quota.nth(0).boundingBox();
  const theme = await page.getByRole("banner").getByRole("button", { name: "主題" }).boundingBox();
  expect([box!.width, box!.height, box!.y]).toEqual([theme!.width, theme!.height, theme!.y]);
  const tip = page.locator(".tip-layer");
  await quota.nth(0).hover();
  await expect(tip).toBeVisible();
  await expect(tip).toHaveText(/^5h：已用 42%，.+重置 \(.+\)\n訂閱配額，agent 回報$/);
  await quota.nth(1).hover();
  await expect(tip).toHaveText(/^7d：已用 87%，.+重置 \(.+\)\n訂閱配額，agent 回報$/);
  await page.mouse.move(0, 400);
  // 待處理 (頂列的鈴鐺)：誘餌檔停止的 Environment，解除前先確認
  const bell = page.getByRole("banner").getByRole("button", { name: /^待處理/ });
  await bell.click();
  const alerts = page.getByRole("region", { name: "待處理" });
  await expect(alerts).toContainText("sandbox 讀取誘餌");
  await alerts.getByRole("button", { name: "解除" }).click();
  await page.getByRole("dialog", { name: "解除誘餌檔的鎖" }).getByRole("button", { name: "解除" }).click();
  await expect(alerts).not.toContainText("sandbox");
  // 配額用到 80% 以上列入待處理；× 略過 24 小時 (存在這個瀏覽器)
  await expect(alerts).toContainText("訂閱配額每週已用 87%");
  await alerts.getByRole("button", { name: /^略過：訂閱配額/ }).click();
  await expect(alerts.locator(".bell-list li:not(.skipped)").filter({ hasText: "訂閱配額" })).toHaveCount(0);
  // 略過的可還原
  await alerts.getByText(/^已略過 1 項/).click();
  await expect(alerts.locator(".skipped")).toContainText("訂閱配額");
  await page.reload();
  await bell.click();
  await expect(alerts).toContainText("Playwright、Chromium 已安裝");
  await expect(alerts.locator(".bell-list li:not(.skipped)").filter({ hasText: "訂閱配額" })).toHaveCount(0);
  await alerts.getByText(/^已略過 1 項/).click();
  await alerts.getByRole("button", { name: "還原" }).click();
  await expect(alerts.locator(".bell-list li").filter({ hasText: "訂閱配額" }).getByRole("button", { name: /^略過/ })).toBeVisible();
  await page.keyboard.press("Escape");
  // 網路：依網域彙整，被拒的在前；一鍵允許先確認
  const net = page.getByRole("region", { name: "網路" });
  await expect(net.locator("tbody tr").first()).toContainText("blocked0.example.com");
  await expect(net.locator("tbody tr").first()).toContainText("default");
  await net.locator("tbody tr").first().getByRole("button", { name: "允許" }).click();
  await expect(page.getByRole("dialog", { name: "加入網路白名單" })).toBeVisible();
  await page.getByRole("dialog").getByRole("button", { name: "取消" }).click();
  // 時間範圍
  await page.getByRole("group", { name: "時間範圍" }).getByRole("button", { name: "7 天" }).click();
  await expect(page.getByRole("group", { name: "時間範圍" }).getByRole("button", { name: "7 天" })).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByRole("region", { name: "Review 進度" })).toContainText("14/20");
  // 自訂：隱藏 Logs、加回訂閱配額、把系統改成大
  await page.locator(".ovtop").getByRole("button", { name: "自訂" }).click();
  await page.getByRole("button", { name: "隱藏 Logs" }).click();
  await expect(page.getByRole("region", { name: "Logs" })).toHaveCount(0);
  await page.getByRole("button", { name: "+ 訂閱配額" }).click();
  await page.getByRole("combobox", { name: "系統 大小" }).selectOption("4");
  await page.getByRole("button", { name: "系統 往前" }).click();
  await page.locator(".ov-editbar").getByRole("button", { name: "完成", exact: true }).click();
  await page.reload();
  await expect(page.getByRole("region", { name: "Logs" })).toHaveCount(0);
  await expect(page.getByRole("region", { name: "訂閱配額" })).toContainText("42%");
  await expect(page.getByRole("region", { name: "系統" })).toHaveClass(/w4/);
  await expect(page.getByRole("group", { name: "時間範圍" }).getByRole("button", { name: "7 天" })).toHaveAttribute("aria-pressed", "true");
  // 重設回預設
  await page.locator(".ovtop").getByRole("button", { name: "自訂" }).click();
  await page.getByRole("button", { name: "重設" }).click();
  await page.locator(".ov-editbar").getByRole("button", { name: "完成", exact: true }).click();
  await expect(page.getByRole("region", { name: "Logs" })).toBeVisible();
  await expect(page.getByRole("region", { name: "訂閱配額" })).toHaveCount(0);
  await done();
});

test("條款風險：C 說明、B 儲存前警告、A 與 D 紅色不可略過 (鈴鐺、設定、GitLab 頁)、條件解除後消失、帳號只顯示成文字", async ({ page }) => {
  const done = await guard(page);
  await page.request.get("/__e2e/terms?live=1&key=0&missing=&triggers=alice");
  await login(page);
  // 觸發者在「設定 → 任務佇列」
  await page.goto("/#/settings/queue");
  const trusted = page.getByLabel("觸發者", { exact: true });
  await expect(trusted).toHaveValue("alice");
  // C：OAuth 一人，觸發者 (全域、MR、Issue) 下方的灰色說明 (信任的使用者不算人數，下方沒有)
  const notes = page.locator(".callout-note");
  await expect(notes).toHaveCount(3);
  await expect(notes.first()).toContainText("說明");
  await expect(notes.first()).toContainText("使用 Claude 訂閱 (OAuth)：只能由你本人觸發，請勿用自動化代替他人觸發。");
  await expect(page.locator(".callout-caution")).toHaveCount(0);

  // B：變更後會停止 → 儲存前警告 (黃)；取消不儲存
  await trusted.fill("alice bob");
  const save = page.locator(".savebar").getByRole("button", { name: "儲存" });
  const saves: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "POST" && r.url().endsWith("/api/settings/config")) saves.push(r.url());
  });
  await save.click();
  const warn = page.getByRole("dialog", { name: "停止處理 GitLab 任務" });
  await expect(warn.locator(".callout-warning")).toContainText("變更後將停止處理 GitLab 任務：使用 Claude 訂閱 (OAuth) 時，只能有一人可觸發。");
  const legal = warn.getByRole("link", { name: "條款說明" });
  await expect(legal).toHaveAttribute("href", "https://code.claude.com/docs/en/legal-and-compliance");
  await expect(legal).toHaveAttribute("rel", "noopener noreferrer");
  await warn.getByRole("button", { name: "取消" }).click();
  await expect(warn).toBeHidden();
  expect(saves).toEqual([]);
  // 仍可儲存 (之後由 core 阻擋)
  await save.click();
  await warn.getByRole("button", { name: "仍要儲存" }).click();
  await expect(page.getByRole("status")).toContainText("已儲存");
  expect(saves).toHaveLength(1);

  // A：紅色 (信任的使用者下方、鈴鐺、GitLab 頁)，沒有略過
  const caution = page.locator(".callout-caution");
  await expect(caution).toHaveCount(3);
  await expect(caution.first()).toContainText("已停止處理 GitLab 任務：目前使用 Claude 訂閱 (OAuth)，但有 2 人可觸發：alice、bob。");
  await expect(caution.first().getByRole("link", { name: "條款說明" })).toBeVisible();
  await expect(notes).toHaveCount(0);
  const bell = page.getByRole("banner").getByRole("button", { name: /^待處理/ });
  await expect(bell.locator(".bell-cnt.bad")).toBeVisible();
  await bell.click();
  const row = page.getByRole("region", { name: "待處理" }).locator("li", { hasText: "已停止處理 GitLab 任務" });
  await expect(row.getByRole("link", { name: "前往設定" })).toHaveAttribute("href", "#/settings/queue");
  await expect(row.getByRole("link", { name: "條款說明" })).toHaveAttribute("target", "_blank");
  await expect(row.getByRole("button", { name: /^略過/ })).toHaveCount(0);
  await page.keyboard.press("Escape");
  // 存的略過紀錄也不採用
  await page.evaluate(() => localStorage.setItem("uran.alerts.dismissed", JSON.stringify({ "terms:blocked": Date.now() })));
  await page.goto("/#/gitlab");
  const auto = page.locator(".callout-caution");
  await expect(auto).toContainText("有 2 人可觸發");
  await expect(auto.getByRole("link", { name: "前往設定" })).toHaveAttribute("href", "#/settings/queue");
  await expect(bell.locator(".bell-cnt.bad")).toBeVisible();

  // 設定 API key：A 消失；容器沒有載入 key：D (紅、不可略過)
  await page.request.get("/__e2e/terms?key=1");
  await page.reload();
  await expect(page.getByRole("heading", { name: "GitLab", level: 1 })).toBeVisible();
  await expect(page.locator(".callout")).toHaveCount(0);
  await page.request.get("/__e2e/terms?missing=default");
  await page.reload();
  await expect(page.locator(".callout-caution")).toHaveText(/已停止處理 GitLab 任務：環境 default 尚未載入 API key，請重建容器。/);
  await bell.click();
  const d = page.getByRole("region", { name: "待處理" }).locator("li", { hasText: "尚未載入 API key" });
  await expect(d.getByRole("button", { name: /^略過/ })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await page.request.get("/__e2e/terms?missing=");
  await page.reload();
  await expect(page.getByRole("heading", { name: "GitLab", level: 1 })).toBeVisible();
  await expect(page.locator(".callout")).toHaveCount(0);

  // 含 HTML 的帳號 (core 送來的訊息)：只顯示成文字，不執行
  await page.request.get(`/__e2e/terms?key=0&triggers=${encodeURIComponent("alice,<img src=x onerror=alert(1)>")}`);
  await page.reload();
  await expect(page.locator(".callout-caution")).toContainText("alice、<img src=x onerror=alert(1)>");
  await expect(page.locator(".callout-caution img")).toHaveCount(0);

  await page.request.get("/__e2e/terms?live=0&key=0&missing=&triggers=alice,bob");
  await done();
});

test("任務頁：說明與流程列、類型、來源、對話欄；Thread 的任務縮排在父任務下；repo 任務不列", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/tasks?status=all");
  const ov = page.getByRole("region", { name: "任務總覽" });
  // 說明收在 ⓘ (不另佔一列)；自動接單是流程的第一格，連到設定
  await expect(ov.locator(".callout, .msgbar")).toHaveCount(0);
  await ov.getByRole("button", { name: "任務的說明" }).focus();
  await expect(page.locator(".tip-layer")).toContainText("各由一段對話執行");
  await expect(page.locator(".tip-layer")).toContainText("clone、push 的 repo 不算任務");
  const flow = ov.getByRole("list", { name: "流程" }).locator("> li");
  await expect(flow).toHaveCount(6);
  await expect(flow.nth(0)).toContainText("自動接單");
  await expect(flow.nth(0).getByRole("link", { name: "auto-1" })).toHaveAttribute("href", "#/settings/queue");
  await expect(flow.nth(1)).toContainText("來源 (24 小時)");
  await expect(flow.nth(2)).toContainText("佇列中");
  await expect(flow.nth(2).getByRole("link", { name: "1 個等你回答" })).toHaveAttribute("href", "#/tasks?status=human");
  await expect(flow.nth(3).getByRole("link")).toHaveAttribute("href", "#/tasks?status=running");
  await expect(flow.nth(4).getByRole("link", { name: /^今天失敗/ })).toHaveAttribute("href", "#/tasks?status=failed");
  await expect(flow.nth(4)).toContainText("今天完成／失敗");
  await expect(flow.nth(5).getByRole("link", { name: /auto-1/ })).toHaveAttribute("href", "#/agents/auto-1");
  const table = page.locator("main table.grid");
  await expect(table.locator("thead th")).toHaveText(["", "ID", "標題", "類型", "來源", "狀態", "Agent", "對話", "結果", "建立時間"]);
  // repo 任務 (#30) 不列；Thread 的任務 (#31) 接在父任務 #12 下方
  await expect(table.locator("tbody tr", { hasText: "clone team/app" })).toHaveCount(0);
  const ids = await table.locator("tbody tr td.tk-id").allTextContents();
  expect(ids.indexOf("31")).toBe(ids.indexOf("12") + 1);
  const child = table.locator("tbody tr", { hasText: "補登入流程的整合測試" });
  await expect(child.locator(".tk-branch")).toBeVisible();
  await expect(child.locator(".tk-src")).toHaveText("Thread #12");
  await expect(table.locator("tbody tr", { hasText: "失敗的任務" }).locator("td").nth(3)).toHaveText("MR");
  await expect(table.locator("tbody tr", { hasText: "整理 roadmap" }).locator(".tk-src")).toHaveText("手動");
  // 依欄位排序時不縮排
  await page.getByRole("button", { name: "ID" }).click();
  await expect(child.locator(".tk-branch")).toHaveCount(0);
  await done();
});

test("核准：內容分成說明、警告、欄位與 Agent 寫的內容；通知可關閉", async ({ page }) => {
  const at = (min: number) => new Date(Date.now() + min * 60_000).toISOString();
  const sha = "0123456789abcdef0123456789abcdef01234567";
  const item = (id: number, action: string, summary: string) => ({ id, action, agent: "main", task_id: 0, summary, status: "pending", created: at(-1), expires: at(60 + id) });
  // 推播會帶假伺服器自己的資料
  await page.route("**/api/stream", (r) => r.abort());
  await page.route(/\/api\/approvals(\?|$)/, (r) =>
    r.fulfill({
      json: [
        item(1, "gitlab comment", "main wants to comment on group/app!42 at src/a.rs:12: **結論**：<img src=x>\n\n- 第一點\n- 第二點"),
        item(2, "push ci", `FORCE PUSH: replaces ${sha} (commits after it on the branch are lost); push fix (${sha}) to group/app: 3 commits, changes 1 CI file; CI config: ".gitlab-ci.yml"`),
      ],
    }),
  );
  const notice = (id: number, text: string) => ({ id, created: at(-id), agent: "main", kind: "action", text });
  const list = [notice(1, "第一則"), notice(2, "第二則"), notice(3, "第三則")];
  await page.route("**/api/notices", (r) => r.fulfill({ json: list }));
  await login(page);
  await page.goto("/#/approvals");
  const comment = page.getByRole("article", { name: "GitLab 留言" });
  await expect(comment.getByRole("heading")).toHaveText("在 group/app!42 留言");
  await expect(comment.locator(".ap-fields")).toHaveText("程式碼行src/a.rs:12");
  // 純文字，保留換行，不套用 markdown
  await expect(comment.getByLabel("留言", { exact: true })).toHaveText("**結論**：<img src=x>\n\n- 第一點\n- 第二點");
  expect(await page.locator("main img").count()).toBe(0);
  // 署名在標題列；原文只在已處理的展開後
  await expect(comment.locator(".ap-meta")).toHaveText("main");
  await expect(comment.getByRole("button", { name: "原文" })).toHaveCount(0);
  const push = page.getByRole("article", { name: "推送" });
  await expect(push.getByRole("heading")).toHaveText("Force push 到 group/app，改到 1 個 CI 檔案");
  await expect(push.getByRole("list", { name: "注意" })).toContainText("會覆寫 0123456789ab");
  await push.getByRole("button", { name: "核准" }).click();
  await expect(page.getByRole("dialog")).toContainText("會覆寫 0123456789ab");
  await page.getByRole("dialog").getByRole("button", { name: "取消" }).click();
  // 通知：關一則、全部清除；重新整理後還是關的
  const notices = page.getByRole("region", { name: "通知" });
  await notices.getByRole("article").filter({ hasText: "第二則" }).getByRole("button", { name: "關閉這則通知" }).click();
  await expect(notices.getByRole("article")).toHaveCount(2);
  await page.reload();
  await expect(notices.getByRole("article")).toHaveCount(2);
  await notices.getByRole("button", { name: "全部清除" }).click();
  await expect(notices).toHaveCount(0);
});

/** 以假的 `Notification` 記下發出的通知 (`window.__made`)，權限已允許 */
async function fakeNotifications(page: Page) {
  await page.addInitScript(() => {
    const made: unknown[] = [];
    class N {
      static permission = "granted";
      static requestPermission = async () => "granted";
      onclick: (() => void) | null = null;
      constructor(public title: string, public o: { body: string; tag: string }) {
        made.push(this);
      }
      closed = false;
      close() {
        this.closed = true;
      }
    }
    Object.assign(window, { __made: made });
    Object.defineProperty(window, "Notification", { value: N });
  });
}

test("Agent 改完設定：只開「核准通知」也發，點了開啟要檢視的環境；鈴鐺列到檢視完", async ({ page, request }) => {
  await fakeNotifications(page);
  type Made = { title: string; o: { body: string }; onclick: () => void };
  const made = () => page.evaluate(() => (window as unknown as { __made: Made[] }).__made.map((n) => [n.title, n.o.body]));
  const add = (kind: string, text: string) => request.get(`/__e2e/notices?${new URLSearchParams({ kind, text })}`);
  await login(page);
  await page.goto("/#/settings/general");
  const first = page.waitForResponse((r) => r.url().endsWith("/api/notices"));
  await page.getByRole("region", { name: "這個瀏覽器" }).getByRole("switch", { name: "核准通知" }).click();
  await first;
  await expect.poll(async () => (await made()).length).toBe(1);

  await add("agent", "沒開 Agent 通知");
  await request.get("/__e2e/claude-edit?env=web&phase=review");
  await add("claude_review", "the Claude settings of environment web are ready for review");
  await expect.poll(async () => (await made()).slice(1), { timeout: 15_000 }).toEqual([["uran", "環境 web 的 Claude 設定改好了，等你檢視"]]);
  await add("tuned", 'main changed its own model: null → "opus"');
  await expect.poll(async () => (await made()).slice(2), { timeout: 15_000 }).toEqual([["uran", "Agent main 改了自己的模型"]]);

  await page.goto("/#/environments");
  await expect(page.getByRole("region", { name: "環境 web" }).getByRole("link", { name: "Claude 設定待檢視" })).toBeVisible();
  await page.evaluate(() => (window as unknown as { __made: Made[] }).__made[1]!.onclick());
  await expect(page).toHaveURL(/#\/environments\/web\?section=claude$/);

  await page.getByRole("button", { name: /^待處理/ }).click();
  await expect(page.getByText("1 個環境的 Claude 設定改好了，等你檢視")).toBeVisible();
});

test("Agent 通知：開啟後新的才發，點了開啟對話；可以不顯示內容；不受信任的不顯示；登出時說一聲", async ({ page, request }) => {
  await fakeNotifications(page);
  await page.clock.install();
  type Made = { title: string; o: { body: string }; onclick: () => void };
  const made = () => page.evaluate(() => (window as unknown as { __made: Made[] }).__made.map((n) => [n.title, n.o.body]));
  const add = (q: Record<string, string>) => request.get(`/__e2e/notices?${new URLSearchParams({ kind: "agent", ...q })}`);
  await login(page);
  await add({ text: "開啟前的" });
  await page.goto("/#/settings/general");
  const card = page.getByRole("region", { name: "這個瀏覽器" });
  await expect(card.getByRole("switch", { name: "通知顯示內容" })).toHaveCount(0);
  const first = page.waitForResponse((r) => r.url().endsWith("/api/notices"));
  await card.getByRole("switch", { name: "Agent 通知" }).click();
  await first;
  await expect(card.getByRole("switch", { name: "Agent 通知" })).toBeChecked();
  await expect(card.getByRole("switch", { name: "核准通知" })).not.toBeChecked();
  await expect.poll(made).toEqual([["uran", "已開啟 Agent 通知"]]);

  const chat = "0f8fad5b-d9cb-469f-a165-70867728950e";
  await add({ text: "測試全過", chat });
  await expect.poll(made, { timeout: 15_000 }).toEqual([["uran", "已開啟 Agent 通知"], ["Agent main · 修登入", "測試全過"]]);
  await add({ text: "點這個連結", chat, untrusted: "1" });
  await expect.poll(async () => (await made())[2], { timeout: 15_000 }).toEqual(["Agent main", "有一則通知，到 uran 看內容"]);
  await card.getByRole("switch", { name: "通知顯示內容" }).click();
  await add({ text: "私人內容", chat });
  await expect.poll(async () => (await made())[3], { timeout: 15_000 }).toEqual(["Agent main", "有一則通知，到 uran 看內容"]);

  await page.goto("/#/approvals");
  const row = page.getByRole("region", { name: "通知" }).getByRole("article").filter({ hasText: "點這個連結" });
  await expect(row).toContainText("Agent 通知");
  await expect(row).toContainText("不受信任");
  await expect(row.getByRole("link", { name: "開啟對話" })).toHaveAttribute("href", `#/chats/${chat}`);
  await page.evaluate(() => (window as unknown as { __made: Made[] }).__made[1]!.onclick());
  await expect(page).toHaveURL(new RegExp(`#/chats/${chat}$`));

  // 正在看那段對話：不發，只列在清單
  const before = (await made()).length;
  await add({ text: "看得到的", chat });
  await page.waitForTimeout(6_000);
  expect((await made()).length).toBe(before);

  // 別的分頁關掉後，這個分頁不再發
  await page.goto("/#/tasks");
  const other = await page.context().newPage();
  await other.goto("/");
  await other.evaluate(() => localStorage.setItem("uran.notify.agent", "off"));
  await add({ text: "已關閉", chat });
  await page.waitForTimeout(6_000);
  expect((await made()).length).toBe(before);
  await other.evaluate(() => localStorage.setItem("uran.notify.agent", "on"));
  await other.close();

  // 登入到期：隱藏的分頁發最後一則
  await page.route("**/api/**", (r) => r.fulfill({ status: 401, json: { error: "login required" } }));
  await page.evaluate(() => {
    Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await page.clock.runFor(61_000);
  await expect.poll(async () => (await made()).at(-1)).toEqual(["uran", "已登出，重新登入前收不到通知"]);
  // 重新登入：收掉，不然下次到期只會無聲取代
  const closed = () => page.evaluate(() => (window as unknown as { __made: { closed: boolean }[] }).__made.at(-1)!.closed);
  expect(await closed()).toBe(false);
  await page.unroute("**/api/**");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect.poll(closed).toBe(true);
});

test("Agent 通知：收合的不算看過，看過的收合後仍算；頁面留著重新登入時，期間的不補發", async ({ page, request }) => {
  await fakeNotifications(page);
  const count = () => page.evaluate(() => (window as unknown as { __made: unknown[] }).__made.length);
  const add = (text: string) => request.get(`/__e2e/notices?kind=agent&text=${text}`);
  await login(page);
  for (const t of ["n1", "n2", "n3", "n4"]) await add(t);
  await page.goto("/#/approvals");
  const list = page.getByRole("region", { name: "通知" });
  // 看過而收起的鈴鐺項目 (以最新一則的時間區分)
  const cleared = () => page.evaluate(() => new Set(JSON.stringify({ ...localStorage }).match(/agent_notices:\d+/g) ?? []).size);
  await expect(list.getByRole("article").filter({ hasText: "n4" })).toBeVisible();
  await expect(list.getByRole("article").filter({ hasText: "n1" })).toHaveCount(0);
  await page.waitForTimeout(4_000);
  expect(await cleared()).toBe(0);
  await list.getByRole("button", { name: /^全部 \d+ 則$/ }).click();
  await expect.poll(cleared, { timeout: 10_000 }).toBe(1);
  await list.getByRole("button", { name: "收合" }).click();
  await add("n5");
  await expect(list.getByRole("article").filter({ hasText: "n5" })).toBeVisible({ timeout: 10_000 });
  await expect.poll(cleared, { timeout: 10_000 }).toBe(2);

  // 分頁在背景時收到的：回到前景才算看過
  const show = (value: string) =>
    page.evaluate((v) => {
      Object.defineProperty(document, "visibilityState", { value: v, configurable: true });
      document.dispatchEvent(new Event("visibilitychange"));
    }, value);
  await add("n6");
  await page.evaluate(() => Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true }));
  await expect(list.getByRole("article").filter({ hasText: "n6" })).toBeVisible({ timeout: 10_000 });
  await page.waitForTimeout(4_000);
  expect(await cleared()).toBe(2);
  await show("visible");
  await expect.poll(cleared, { timeout: 10_000 }).toBe(3);

  // 有未儲存的修改時到期：頁面留著
  await page.evaluate(() => localStorage.setItem("uran.notify.agent", "on"));
  const first = page.waitForResponse((r) => r.url().endsWith("/api/notices"));
  await page.reload();
  await first;
  await page.goto("/#/environments/web?section=claude");
  await page.getByRole("textbox", { name: "環境的 CLAUDE.md" }).fill("# 草稿");
  await page.request.get(`/__e2e/advance?ms=${31 * 60_000}`);
  await page.getByRole("button", { name: "儲存 CLAUDE.md" }).click({ timeout: 2_000 }).catch(() => undefined);
  await expect(page.getByRole("dialog", { name: "重新登入" })).toBeVisible();
  const before = await count();
  await add("登出期間一");
  await add("登出期間二");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.getByRole("dialog", { name: "重新登入" })).toHaveCount(0);
  await page.waitForTimeout(5_000);
  expect(await count()).toBe(before);
  await add("之後的");
  await expect.poll(count, { timeout: 15_000 }).toBe(before + 1);
});
