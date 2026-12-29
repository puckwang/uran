// 更新 uran 後，還開著的舊頁面提示重新整理 (docs/web/README.md「前端是舊版時」)

import { expect, test, type Page } from "@playwright/test";

const NEXT = "fedcba9876543210";

async function signIn(page: Page) {
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

const update = (page: Page) => page.request.get(`/__e2e/build?id=${NEXT}`);
const bar = (page: Page) => page.locator(".stale-bar:visible");
const stored = (page: Page) => page.evaluate(() => sessionStorage.length);
/** 送出一個請求 (換頁讀資料) */
const visit = (page: Page, hash: string) => page.evaluate((h) => void (location.hash = h), hash);

test.beforeEach(async ({ page }) => {
  await page.goto("/");
  await signIn(page);
  await expect(bar(page)).toHaveCount(0);
});
test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("重新載入後草稿還在，瀏覽器不留暫存，提示消失", async ({ page }) => {
  await visit(page, "#/chats/new");
  const area = page.locator("#main textarea").first();
  await area.fill("還沒送出的話");
  await update(page);
  await visit(page, "#/system");
  await expect(bar(page)).toContainText("這是舊版畫面，請重新整理");
  await visit(page, "#/chats/new");
  await bar(page).getByRole("button", { name: "重新整理" }).click();
  await expect(bar(page)).toHaveCount(0);
  await expect.poll(() => stored(page)).toBe(0);
  await expect(area).toHaveValue("還沒送出的話");
});

test("更新後 session 失效：登入畫面也提示，重新載入並登入後草稿還在", async ({ page }) => {
  await visit(page, "#/chats/new");
  await page.locator("#main textarea").first().fill("還沒送出的話");
  await update(page);
  await page.request.get(`/__e2e/advance?ms=${31 * 60_000}`);
  await visit(page, "#/system");
  await expect(page.getByLabel("密碼")).toBeVisible();
  await bar(page).getByRole("button", { name: "重新整理" }).click();
  await expect(bar(page)).toHaveCount(0);
  await expect.poll(() => stored(page)).toBe(0);
  await signIn(page);
  await visit(page, "#/chats/new");
  await expect(page.locator("#main textarea").first()).toHaveValue("還沒送出的話");
});

test("有未儲存的修改：先確認，取消時不動、瀏覽器不留暫存", async ({ page }) => {
  await visit(page, "#/chats/new");
  await page.locator("#main textarea").first().fill("草稿");
  await visit(page, "#/environments/web?section=claude");
  const area = page.locator("[name=env-memory]");
  await area.fill("# 改到一半");
  await update(page);
  await page.evaluate(() => (document.querySelector(".cmdbar button:last-of-type") as HTMLElement).click());
  await bar(page).getByRole("button", { name: "重新整理" }).click();
  const ask = page.getByRole("dialog", { name: "重新整理" });
  await expect(ask).toContainText("放棄 1 項未儲存的變更");
  await expect.poll(() => stored(page)).toBe(0);
  await ask.getByRole("button", { name: "取消" }).click();
  await expect(area).toHaveValue("# 改到一半");
  // 確認後直接重新載入，瀏覽器不再問一次
  let asked = 0;
  page.on("dialog", (d) => {
    asked += 1;
    void d.accept();
  });
  await bar(page).getByRole("button", { name: "重新整理" }).click();
  await ask.getByRole("button", { name: "仍要重新整理" }).click();
  await expect(bar(page)).toHaveCount(0);
  await expect(area).not.toHaveValue("# 改到一半");
  expect(asked).toBe(0);
  await visit(page, "#/chats/new");
  await expect(page.locator("#main textarea").first()).toHaveValue("草稿");
});

test("按下後、離開前打的字也保留", async ({ page }) => {
  await visit(page, "#/chats/new");
  await update(page);
  await visit(page, "#/system");
  await expect(bar(page)).toBeVisible();
  await visit(page, "#/chats/new");
  const area = page.getByRole("textbox", { name: "第一句" });
  await area.fill("abc");
  let release = () => {};
  const held = new Promise<void>((r) => (release = r));
  const asked = new Promise<void>((seen) => void page.route((u) => u.pathname === "/", async (r) => {
    seen();
    await held;
    await r.continue();
  }));
  // 等待期間 Playwright 不能操作頁面：由頁面自己打字
  await page.evaluate(() => {
    const t = document.querySelector("#main textarea") as HTMLTextAreaElement;
    setTimeout(() => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(t, "abc def");
      t.dispatchEvent(new Event("input", { bubbles: true }));
    }, 1500);
  });
  await bar(page).getByRole("button", { name: "重新整理" }).click({ noWaitAfter: true });
  await asked;
  await new Promise((r) => setTimeout(r, 2000));
  release();
  await expect(bar(page)).toHaveCount(0);
  await expect(area).toHaveValue("abc def");
});

test("寫入還在進行：先確認", async ({ page }) => {
  await visit(page, "#/chats/new");
  await update(page);
  await visit(page, "#/system");
  await expect(bar(page)).toBeVisible();
  let release = () => {};
  const held = new Promise<void>((r) => (release = r));
  await page.route("**/api/chats/start", async (r) => {
    await held;
    await r.abort();
  });
  await visit(page, "#/chats/new");
  await page.locator("#main textarea").first().fill("送出中的話");
  await page.locator("#main textarea").first().press("Enter");
  await bar(page).getByRole("button", { name: "重新整理" }).click();
  const ask = page.getByRole("dialog", { name: "重新整理" });
  await expect(ask).toContainText("還有 1 個操作在進行");
  await ask.getByRole("button", { name: "仍要重新整理" }).click();
  await expect(bar(page)).toHaveCount(0);
  // 伺服器可能已收到：不當成還沒送出的草稿，避免再送一次
  await expect(page.getByRole("textbox", { name: "第一句" })).toHaveValue("");
  release();
});

test("登入畫面開著時更新：沒有操作也會提示，重新整理後是新版", async ({ page }) => {
  await page.clock.install();
  await page.context().clearCookies();
  await page.evaluate(() => localStorage.clear());
  await page.goto("/");
  await expect(page.getByLabel("密碼")).toBeVisible();
  await update(page);
  await page.clock.fastForward(61_000);
  await expect(bar(page)).toContainText("這是舊版畫面，請重新整理");
  await bar(page).getByRole("button", { name: "重新整理" }).click();
  await expect(bar(page)).toHaveCount(0);
  await expect(page.locator('meta[name="uran-build"]')).toHaveAttribute("content", NEXT);
});

test("共用的串流停住時：回到視窗就提示", async ({ page }) => {
  await page.goto("about:blank");
  await page.clock.install();
  await page.route("**/api/stream", () => {});
  await page.goto("/#/settings/general");
  await expect(page.locator("#main")).toBeVisible();
  // 其他請求都不通：只剩回到視窗時的那一次
  await page.route((u) => u.pathname.startsWith("/api/") && u.pathname !== "/api/session", (r) => r.abort());
  await update(page);
  await page.clock.fastForward(11_000);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(bar(page)).toBeVisible();
});

test("暫存的草稿屬於別的帳號：不顯示", async ({ page }) => {
  await visit(page, "#/chats/new");
  await page.getByRole("textbox", { name: "第一句" }).fill("別人的草稿");
  await update(page);
  await visit(page, "#/system");
  await expect(bar(page)).toBeVisible();
  await page.route("**/api/session", (r) => r.fulfill({ json: { user: "other" } }));
  await bar(page).getByRole("button", { name: "重新整理" }).click();
  await expect(bar(page)).toHaveCount(0);
  await visit(page, "#/chats/new");
  await expect(page.getByRole("textbox", { name: "第一句" })).toHaveValue("");
  expect(await stored(page)).toBe(0);
});

test("另一個分頁沒有自己的請求：由發現的分頁通知", async ({ page, context }) => {
  const second = await context.newPage();
  await second.goto("/#/system");
  await expect(second.locator("#main")).toBeVisible();
  await update(page);
  // 第二個分頁的請求都不通：只能由另一個分頁得知
  await second.route("**/api/**", (r) => r.abort());
  await visit(page, "#/system");
  await expect(bar(page)).toBeVisible();
  await expect(bar(second)).toBeVisible();
});

for (const start of ["#/chats/new", "#/chats/new?agent=main"]) {
  test(`新對話改選的 Agent 重新載入後不變 (${start})`, async ({ page }) => {
    await update(page);
    await visit(page, "#/system");
    await expect(bar(page)).toBeVisible();
    await visit(page, start);
    const agent = page.getByRole("combobox", { name: "Agent" });
    const area = page.getByRole("textbox", { name: "第一句" });
    await area.fill("給這個 Agent");
    const before = await agent.textContent();
    await agent.click();
    await page.getByRole("option").filter({ hasNotText: before! }).last().click();
    await expect(agent).not.toHaveText(before!, { timeout: 1000 });
    const picked = (await agent.textContent())!;
    await expect(area).toHaveValue("給這個 Agent");
    await bar(page).getByRole("button", { name: "重新整理" }).click();
    await expect(bar(page)).toHaveCount(0);
    await expect(area).toHaveValue("給這個 Agent");
    await expect(agent).toHaveText(picked);
  });
}

test("新對話：再按一次「新增對話」，選的 Agent 不變", async ({ page }) => {
  await visit(page, "#/chats/new");
  const agent = page.getByRole("combobox", { name: "Agent" });
  const before = (await agent.textContent())!;
  await page.getByRole("textbox", { name: "第一句" }).fill("給這個 Agent");
  await agent.click();
  await page.getByRole("option").filter({ hasNotText: before }).last().click();
  await expect(agent).not.toHaveText(before);
  const picked = (await agent.textContent())!;
  await page.locator("#nav").getByRole("link", { name: "新增對話" }).click();
  await expect(page).toHaveURL(/#\/chats\/new$/);
  await expect(agent).toHaveText(picked);
});

test("新對話：草稿改由另一個 Agent 的「新對話」開啟後，不會回到先前的 Agent", async ({ page }) => {
  await visit(page, "#/chats/new");
  const agent = page.getByRole("combobox", { name: "Agent" });
  const before = (await agent.textContent())!;
  await page.getByRole("textbox", { name: "第一句" }).fill("改給另一個");
  await agent.click();
  const other = (await page.getByRole("option").filter({ hasNotText: before }).last().textContent())!.trim();
  await page.keyboard.press("Escape");
  await visit(page, `#/chats/new?agent=${encodeURIComponent(other)}`);
  await expect(agent).toContainText(other);
  await visit(page, "#/system");
  await expect(agent).toHaveCount(0);
  await visit(page, "#/chats/new");
  await expect(page.getByRole("textbox", { name: "第一句" })).toHaveValue("改給另一個");
  await expect(agent).toContainText(other);
});

test("新對話：改選 Agent 後重新登入，還是改選的 Agent", async ({ page }) => {
  await visit(page, "#/chats/new?agent=main");
  const agent = page.getByRole("combobox", { name: "Agent" });
  const text = page.getByRole("textbox", { name: "第一句" });
  await text.fill("改選的");
  const before = (await agent.textContent())!;
  await agent.click();
  await page.getByRole("option").filter({ hasNotText: before }).last().click();
  const picked = (await agent.textContent())!;
  expect(picked).not.toBe(before);
  await page.request.get(`/__e2e/advance?ms=${31 * 60_000}`);
  // 送出任一個請求才發現失效
  await text.press("Enter");
  await expect(page.getByLabel("密碼")).toBeVisible();
  await signIn(page);
  // 沒送出的留在對話裡，取回後 Agent 還是改選的
  await page.locator(".ch-out").getByRole("button", { name: "取回" }).click();
  await expect(text).toHaveValue("改選的");
  await expect(agent).toHaveText(picked);
});

test("等待 uran 回應時 session 到期：重新登入的畫面可以操作", async ({ page }) => {
  await visit(page, "#/environments/web?section=claude");
  const area = page.locator("[name=env-memory]");
  await area.fill("# 改到一半");
  await update(page);
  await page.evaluate(() => (document.querySelector(".cmdbar button:last-of-type") as HTMLElement).click());
  await expect(bar(page)).toBeVisible();
  let release = () => {};
  const held = new Promise<void>((r) => (release = r));
  await page.route("**/api/session", async (r) => {
    await held;
    await r.continue();
  });
  await bar(page).getByRole("button", { name: "重新整理" }).click();
  await page.request.get(`/__e2e/advance?ms=${31 * 60_000}`);
  await page.evaluate(() => (document.querySelector(".cmdbar button:last-of-type") as HTMLElement).click());
  await expect(page.getByRole("dialog", { name: "重新登入" })).toBeVisible();
  const answered = page.waitForResponse("**/api/session");
  release();
  await answered;
  await page.waitForTimeout(200);
  expect(await page.locator("dialog[open]").count()).toBe(1);
  await signIn(page);
  await expect(area).toHaveValue("# 改到一半");
});

test("uran 沒有回應：留在原頁並說明，有回應後才重新載入", async ({ page }) => {
  await visit(page, "#/environments/web?section=claude");
  const area = page.locator("[name=env-memory]");
  await area.fill("# 改到一半");
  await update(page);
  await page.evaluate(() => (document.querySelector(".cmdbar button:last-of-type") as HTMLElement).click());
  await expect(bar(page)).toBeVisible();
  await page.route("**/api/session", (r) => r.abort());
  const press = bar(page).getByRole("button", { name: "重新整理" });
  await press.click();
  await expect(bar(page)).toContainText("uran 沒有回應");
  await expect(area).toHaveValue("# 改到一半");
  expect(await stored(page)).toBe(0);
  // 未儲存的修改照常提醒
  await visit(page, "#/system");
  await expect(page.getByRole("dialog", { name: "離開這一頁" })).toContainText("放棄 1 項未儲存的變更");
  await page.getByRole("dialog", { name: "離開這一頁" }).getByRole("button", { name: "取消" }).click();
  await page.unroute("**/api/session");
  await press.click();
  await page.getByRole("dialog", { name: "重新整理" }).getByRole("button", { name: "仍要重新整理" }).click();
  await expect(bar(page)).toHaveCount(0);
});

test("選到一半的回答：重新載入前先問，換頁不問", async ({ page }) => {
  await visit(page, "#/chats/new?agent=main");
  await page.getByRole("textbox", { name: "第一句" }).fill("問我複選");
  await update(page);
  await page.getByRole("button", { name: "送出" }).click();
  const card = page.getByRole("group", { name: "Agent 的問題" }).first();
  await card.getByRole("button", { name: "JSON" }).click();
  await expect(bar(page)).toBeVisible();
  await bar(page).getByRole("button", { name: "重新整理" }).click();
  const ask = page.getByRole("dialog", { name: "重新整理" });
  await expect(ask).toContainText("放棄 1 項未儲存的變更");
  await ask.getByRole("button", { name: "取消" }).click();
  await visit(page, "#/system");
  await expect(page.getByRole("heading", { name: "系統" })).toBeVisible();
});

test("重新載入後的頁面帶新的 build id", async ({ page }) => {
  await update(page);
  await visit(page, "#/system");
  await bar(page).getByRole("button", { name: "重新整理" }).click();
  await expect(bar(page)).toHaveCount(0);
  await expect(page.locator('meta[name="uran-build"]')).toHaveAttribute("content", NEXT);
});

test("窄視窗：提示不超出畫面", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 640 });
  await update(page);
  await visit(page, "#/system");
  await expect(bar(page)).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBeLessThanOrEqual(0);
});
