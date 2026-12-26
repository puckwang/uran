// 未儲存的修改不會不見 (docs/web/components.md「未儲存的修改」)：別處改過、儲存期間接著打字、session 到期後重新登入，
// 以及關閉後才失敗的新增。

import { expect, test, type Page } from "@playwright/test";

async function signIn(page: Page, user = "uran") {
  await page.getByLabel("帳號").fill(user);
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
}

async function login(page: Page) {
  await page.goto("/");
  await signIn(page);
  await expect(page.locator("#main")).toBeVisible();
}

/** 別處 (CLI、另一個分頁) 的寫入 */
async function elsewhere(page: Page, path: string, body: unknown) {
  const status = await page.evaluate(
    async ([p, b]) => (await fetch(p!, { method: "POST", headers: { "Content-Type": "application/json", "X-Uran-CSRF": localStorage.getItem("uran.csrf")! }, body: b })).status,
    [path, JSON.stringify(body)],
  );
  expect(status).toBe(200);
}

const WEB = { name: "web", domains_mode: "append", domains: ["registry.example.com"], packages_mode: "ignore", npm: ["react", "vite"], nuget: [], pypi: [], package_requests: "approve", lifecycle: "always", idle_minutes: 30 };

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/delay?clear=1");
  await request.get("/__e2e/reset");
});

test("環境設定：別處改了其他欄位時草稿留著並跟上；改到同一個欄位時提示，可讀入最新內容", async ({ page }) => {
  await login(page);
  await page.goto("/#/environments/web");
  const form = page.getByRole("form", { name: "環境設定" });
  const domains = form.locator("[name=domains]");
  await domains.fill("mine.example.com");
  await elsewhere(page, "/api/environments/save", { ...WEB, npm: ["left-pad"] });
  await page.getByRole("button", { name: "重新整理" }).click();
  await expect(form.locator("[name=npm]")).toHaveValue("left-pad");
  await expect(domains).toHaveValue("mine.example.com");
  await expect(form.getByText("有未儲存的變更")).toBeVisible();
  await expect(form.getByText("已在別處改過")).toHaveCount(0);

  await elsewhere(page, "/api/environments/save", { ...WEB, npm: ["left-pad"], domains: ["theirs.example.com"] });
  await page.getByRole("button", { name: "重新整理" }).click();
  await expect(form.getByText("「網域」在你編輯時已在別處改過")).toBeVisible();
  await expect(domains).toHaveValue("mine.example.com");
  // 儲存前列出兩邊的值，確認後才蓋掉
  const saves: string[] = [];
  page.on("request", (r) => {
    if (r.url().endsWith("/api/environments/save")) saves.push(r.url());
  });
  await form.getByRole("button", { name: "儲存環境設定" }).click();
  const ask = page.getByRole("dialog", { name: "蓋掉別處的修改" });
  await expect(ask).toContainText("theirs.example.com");
  await expect(ask).toContainText("mine.example.com");
  await ask.getByRole("button", { name: "取消" }).click();
  expect(saves).toEqual([]);
  await form.getByRole("button", { name: "讀入最新內容" }).click();
  await expect(domains).toHaveValue("theirs.example.com");
  await expect(form.getByText("有未儲存的變更")).toHaveCount(0);
});

test("環境設定與 CLAUDE.md：儲存期間接著打的字留著，不誤報別處改過", async ({ page, request }) => {
  await login(page);
  await page.goto("/#/environments/web?section=claude");
  await request.get("/__e2e/delay?method=POST&path=/api/environments/claude/save&ms=600");
  const area = page.getByRole("textbox", { name: "環境的 CLAUDE.md" });
  await area.fill("# 第一版");
  await page.getByRole("button", { name: "儲存 CLAUDE.md" }).click();
  await area.fill("# 第一版\n接著打");
  await expect(page.locator("#toasts").getByText("已儲存 CLAUDE.md")).toBeVisible();
  await page.waitForTimeout(1500);
  await expect(area).toHaveValue("# 第一版\n接著打");
  await expect(page.getByText("已在別處改過")).toHaveCount(0);

  await request.get("/__e2e/delay?method=POST&path=/api/environments/save&ms=600");
  await page.getByRole("navigation", { name: "環境的區塊" }).getByRole("link", { name: "網域", exact: true }).click();
  const domains = page.locator("[name=domains]");
  await domains.fill("a.example.com\n\n");
  await page.getByRole("button", { name: "儲存環境設定" }).click();
  await domains.fill("a.example.com\nb.example.com");
  await expect(page.locator("#toasts").getByText("已儲存 web")).toBeVisible();
  await page.waitForTimeout(1500);
  await expect(domains).toHaveValue("a.example.com\nb.example.com");
  await expect(page.getByText("已在別處改過")).toHaveCount(0);
});

test("CLAUDE.md 在別處改過：草稿留著並提示", async ({ page }) => {
  await login(page);
  await page.goto("/#/environments/web?section=claude");
  const area = page.getByRole("textbox", { name: "環境的 CLAUDE.md" });
  await area.fill("# 我的草稿");
  await elsewhere(page, "/api/environments/claude/save", { name: "web", file: "memory", text: "# 別人改的" });
  await page.getByRole("button", { name: "重新整理" }).click();
  await expect(page.getByText("「CLAUDE.md」在你編輯時已在別處改過")).toBeVisible();
  await expect(area).toHaveValue("# 我的草稿");
  await page.getByRole("button", { name: "讀入最新內容" }).click();
  await expect(area).toHaveValue("# 別人改的");
});

/** 開著對話框、有未儲存的修改時讓 session 到期 */
async function expire(page: Page) {
  await page.goto("/#/environments/web?section=claude");
  await page.getByRole("textbox", { name: "環境的 CLAUDE.md" }).fill("# 打了三十分鐘的草稿");
  await page.request.get(`/__e2e/advance?ms=${31 * 60_000}`);
  // 背景的讀取可能先發現到期而藏起頁面，這時按不到
  await page.getByRole("button", { name: "儲存 CLAUDE.md" }).click({ timeout: 2_000 }).catch(() => undefined);
  await expect(page.getByRole("dialog", { name: "重新登入" })).toBeVisible();
}

test("session 到期：同一個帳號重新登入後接著編輯；期間看不到頁面內容，草稿不寫入瀏覽器", async ({ page }) => {
  await login(page);
  await expire(page);
  const area = page.locator("[name=env-memory]");
  await expect(area).toBeHidden();
  await expect(page.locator("#toasts")).toBeHidden();
  // Esc (連按) 關不掉，頁面仍看不到
  for (let i = 0; i < 3; i++) await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog", { name: "重新登入" })).toBeVisible();
  await expect(area).toBeHidden();
  // 上一頁也不會露出頁面或擋住登入
  await page.evaluate(() => (window.location.hash = "#/tasks"));
  await expect(page.locator("#main")).toBeHidden();
  // 密碼錯誤仍在登入畫面
  await page.getByLabel("密碼").fill("wrong password");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.getByText("帳號或密碼錯誤")).toBeVisible();
  await expect(area).toBeHidden();
  expect(await page.evaluate(() => JSON.stringify({ ...localStorage, ...sessionStorage }))).not.toContain("三十分鐘");

  await signIn(page);
  await expect(page.getByRole("dialog", { name: "重新登入" })).toHaveCount(0);
  await expect(page.getByText("放棄 1 項未儲存的變更？")).toBeVisible();
  await page.getByRole("dialog").getByRole("button", { name: "取消" }).click();
  await expect(area).toHaveValue("# 打了三十分鐘的草稿");
  await page.getByRole("button", { name: "儲存 CLAUDE.md" }).click();
  await expect(page.locator("#toasts").getByText("已儲存 CLAUDE.md")).toBeVisible();
});

test("session 到期：換帳號登入時清除草稿；另一個分頁登出時也清除", async ({ page, context }) => {
  // 假伺服器只有一個帳號：以 other 登入時改成 uran 送出
  await page.route("**/api/login", (r) => {
    const b = r.request().postDataJSON() as { user: string; password: string };
    return r.continue({ postData: JSON.stringify({ ...b, user: "uran" }) });
  });
  await login(page);
  await expire(page);
  await signIn(page, "other");
  const area = page.locator("[name=env-memory]");
  await expect(area).toHaveValue("# web\n");

  await expire(page);
  const second = await context.newPage();
  await second.goto("/");
  await signIn(second);
  await second.getByRole("button", { name: "使用者選單" }).click();
  await second.getByRole("menuitem", { name: "登出" }).click();
  await expect(second.getByRole("button", { name: "登入" })).toBeVisible();
  await expect(page.getByRole("dialog", { name: "重新登入" })).toHaveCount(0);
  await expect(page.locator("[name=env-memory]")).toHaveCount(0);
  await signIn(page);
  await expect(area).toHaveValue("# web\n");
});

test("新增網域：送出中關閉對話框後才失敗，錯誤在訊息列，重開的表單是空的", async ({ page }) => {
  await login(page);
  await page.goto("/#/settings/network");
  await page.route("**/api/settings/network", async (r) => {
    if (r.request().method() !== "POST") return r.fallback();
    await new Promise((ok) => setTimeout(ok, 500));
    await r.fulfill({ status: 409, json: { error: "already exists" } });
  });
  const add = page.getByRole("button", { name: "新增", exact: true });
  await add.click();
  const dlg = page.getByRole("dialog", { name: /新增/ });
  await dlg.getByRole("textbox").fill("new.example.com");
  await dlg.getByRole("button", { name: "新增" }).click();
  await dlg.getByRole("button", { name: "取消" }).click();
  await expect(page.locator("#toasts").getByRole("alert")).toContainText("已存在");
  await add.click();
  await expect(dlg.getByRole("textbox")).toHaveValue("");
  await expect(dlg.locator(".dialog-b").getByRole("alert")).toHaveCount(0);
});
