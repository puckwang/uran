// 建議回答、tool 的時間、遠端控制的選單與唯讀對話、流程執行中的動畫、系統頁的拓樸 (docs/web/)。

import { expect, test, type Page } from "@playwright/test";

const CHAT = "20000000-0000-4000-8000-000000000003";

async function login(page: Page, hash: string) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  await page.goto(`/${hash}`);
}

/** CSP 違規、頁面錯誤、style 屬性 */
async function guard(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if (m.type() === "error" && !/status of 409/.test(m.text())) errors.push(m.text());
  });
  return async () => {
    expect(errors).toEqual([]);
    expect(await page.locator("main [style], dialog [style]").count()).toBe(0);
  };
}

test.use({ actionTimeout: 5000 });
test.beforeEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});
test.afterAll(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("建議回答：點了直接送出一次，失敗可再點，打字後收起；複製在訊息下方，tool 顯示時間", async ({ page, request }) => {
  const done = await guard(page);
  await request.get("/__e2e/replies");
  await login(page, `#/chats/${CHAT}`);
  const replies = page.getByRole("group", { name: "建議的回答" });
  await expect(replies.getByRole("button")).toHaveCount(3);
  // 對齊輸入框
  const left = async (sel: string) => (await page.locator(sel).first().boundingBox())!.x;
  expect(Math.abs((await left(".ch-replies")) - (await left("[data-composer]:has(textarea) .ch-replies ~ *:has(textarea)")))).toBeLessThan(2);
  const box = page.getByRole("textbox", { name: "下一句" });
  await box.fill("寫到一半");
  await expect(replies).toHaveCount(0);
  await box.fill("");
  await expect(replies).toBeVisible();
  await expect(page.getByText("1 分 5 秒").first()).toBeVisible();
  const text = (await page.getByText("改好了，測試也過了").boundingBox())!;
  const copy = (await page.locator(".ch-copy").last().boundingBox())!;
  expect(copy.y).toBeGreaterThanOrEqual(text.y + text.height);
  // 送出失敗：留在對話裡，建議收起；取回後建議回來
  const sent: unknown[] = [];
  let fail = true;
  await page.route("**/api/chats/send", async (route) => {
    sent.push(route.request().postDataJSON());
    if (fail) return route.fulfill({ status: 409, json: { error: "the chat has a running turn; stop it first" } });
    // 對話的新內容還沒讀到：建議也要先收起，不能再點一次
    return route.fulfill({ json: {} });
  });
  const diff = replies.getByRole("button", { name: "先給我看 diff" });
  await diff.click();
  await expect.poll(() => sent.length).toBe(1);
  await expect(page.locator(".ch-out")).toContainText("沒有送出");
  await expect(replies).toHaveCount(0);
  await expect(box).toHaveValue("");
  await page.locator(".ch-out").getByRole("button", { name: "取回" }).click();
  await expect(box).toHaveValue("先給我看 diff");
  await box.fill("");
  // 連點只送一次
  fail = false;
  await diff.evaluate((b: HTMLElement) => (b.click(), b.click()));
  await expect.poll(() => sent.length).toBe(2);
  await expect(replies).toHaveCount(0);
  await page.waitForTimeout(500);
  await expect(replies).toHaveCount(0);
  await expect(box).toHaveValue("");
  await expect(box).toBeFocused();
  expect(sent).toMatchObject([CHAT, CHAT].map((id) => ({ id, text: "先給我看 diff" })));
  await done();
});

test("遠端控制：在 Agent 頁開關，看最近的對話 (唯讀)；對話頁沒有；功能關著時不顯示", async ({ page, request }) => {
  const done = await guard(page);
  await request.get("/__e2e/replies");
  await request.get("/__e2e/remote?state=on");
  await login(page, `#/chats/${CHAT}`);
  await expect(page.locator(".ch-head").getByRole("button", { name: "對話操作" })).toBeVisible();
  await expect(page.locator(".ch-remote")).toHaveCount(0);
  await page.goto("/#/agents/main");
  await page.locator(".ch-remote").click();
  const saved = page.waitForRequest("**/api/agents/save");
  await page.getByRole("menuitemcheckbox", { name: /遠端控制 main/ }).click();
  expect((await saved).postDataJSON()).toMatchObject({ name: "main", remote: true });
  const item = page.getByRole("menuitem", { name: /修正登入頁在 Safari/ });
  await expect(item).toBeVisible();
  await expect(page.locator(".ch-remote-menu")).toContainText("對話與 tool 結果會存到 Anthropic 的伺服器");
  // 同一頁「模式」的開關跟著更新
  await expect(page.locator("main").getByText("對話與 tool 結果會存到 Anthropic 的伺服器")).toHaveCount(2);
  // 長標題不超出選單
  const menu = (await page.locator(".ch-remote-menu").boundingBox())!;
  const row = (await item.locator(".ellipsis").boundingBox())!;
  expect(row.x + row.width).toBeLessThanOrEqual(menu.x + menu.width);
  await item.click();
  await expect(page).toHaveURL(/#\/agents\/main\/remote\/5c1d7a90/);
  await expect(page.getByText("改好了：Safari 不送出")).toBeVisible();
  await expect(page.getByRole("textbox")).toHaveCount(0);
  await expect(page.getByRole("link", { name: "在 Claude 開啟" })).toHaveAttribute("href", /^https:\/\/claude\.ai\/code/);

  await page.route("**/api/settings/config", async (route) => {
    const res = await route.fetch({ headers: { ...(await route.request().allHeaders()), "sec-fetch-site": "same-origin" } });
    const body = (await res.json()) as { entries: { key: string; value: unknown }[] };
    await route.fulfill({ response: res, json: { ...body, entries: body.entries.map((e) => (e.key === "agent.remote_control" ? { ...e, value: false } : e)) } });
  });
  // 等讀完設定才檢查：還沒讀到時本來就不顯示
  await page.goto("about:blank");
  const loaded = page.waitForResponse("**/api/settings/config");
  await page.goto("/#/agents/main");
  await (await loaded).finished();
  await expect(page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "新對話" })).toBeVisible();
  await expect(page.locator(".ch-remote")).toHaveCount(0);
  await done();
});

test("流程：進行中的步驟外框會動，等你時不動；減少動態效果時不動", async ({ page, request }) => {
  const done = await guard(page);
  await login(page, "#/flows/1");
  await page.getByRole("button", { name: "執行" }).click();
  await page.getByRole("dialog").getByLabel("任務").fill("登入逾時改成 30 分鐘");
  await page.getByRole("dialog").getByRole("button", { name: "開始" }).click();
  await expect(page.locator(".fl-node").first()).toBeVisible();
  await expect(page.locator(".fl-live")).toHaveCount(0);
  await request.get("/__e2e/flow-live");
  await expect(page.locator(".fl-live")).toHaveCount(1);
  const anim = () => page.locator(".fl-live").evaluate((e) => getComputedStyle(e).animationName);
  await expect.poll(anim).toMatch(/^(?!none$).+/);
  await page.emulateMedia({ reducedMotion: "reduce" });
  await expect.poll(anim).toBe("none");
  await done();
});

test("系統：拓樸圖點容器看用途、原因與連線；鍵盤可用；清單保留", async ({ page }) => {
  const done = await guard(page);
  await login(page, "#/system");
  await expect(page.locator(".sys-grid")).toBeVisible();
  await page.getByRole("button", { name: "拓樸", exact: true }).click();
  await expect(page).toHaveURL(/#\/system\?view=map$/);
  const ssh = page.getByRole("button", { name: "SSH 簽章 ssh-default，執行中" });
  await ssh.focus();
  await page.keyboard.press("Enter");
  const panel = page.getByRole("complementary");
  await expect(panel).toContainText("持有 SSH 私鑰");
  await expect(panel).toContainText("讀不到私鑰");
  await expect(panel).toContainText("沒有網路");
  // 沿著連線走：agent → 對外連線 → log
  await panel.getByRole("button", { name: "Agent", exact: true }).click();
  await panel.getByRole("button", { name: "對外連線" }).click();
  await expect(panel).toContainText("網際網路");
  await expect(page.getByRole("button", { name: /^對外連線 egress/ })).toHaveAttribute("aria-pressed", "true");
  await panel.getByRole("button", { name: "看 log" }).click();
  await expect(page.getByRole("complementary")).toContainText("Log · egress");
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("complementary")).toHaveCount(0);
  await page.goBack();
  await expect(page.locator(".sys-grid")).toBeVisible();
  await done();
});

test("頭像：表情符號可以選，存成那個字", async ({ page }) => {
  const done = await guard(page);
  await login(page, "#/agents/main?section=basic");
  await page.getByRole("radio", { name: "狐狸" }).check({ force: true });
  const saved = page.waitForRequest("**/api/agents/save");
  await page.getByRole("button", { name: "儲存 Agent 設定" }).click();
  expect((await saved).postDataJSON()).toMatchObject({ name: "main", icon: "🦊" });
  await done();
});
