// 待確認的側欄 (docs/web/confirmations.md)。假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type APIRequestContext, type Page } from "@playwright/test";
import { settle, track } from "./settle";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

async function guard(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if (m.type() === "error" && !/status of 40[09]/.test(m.text())) errors.push(m.text());
  });
  await page.addInitScript(() => {
    document.addEventListener("securitypolicyviolation", (e) => {
      (window as unknown as { __v: string[] }).__v = [...((window as unknown as { __v?: string[] }).__v ?? []), e.effectiveDirective];
    });
  });
  return async () => {
    expect(await page.evaluate(() => (window as unknown as { __v?: string[] }).__v ?? [])).toEqual([]);
    expect(errors).toEqual([]);
    expect(await page.locator(".cf [style], .cf img").count()).toBe(0);
  };
}

const seed = async (request: APIRequestContext) => (await (await request.get("/__e2e/confirmations")).json()) as { main: string; thread: string };
const calls = async (request: APIRequestContext) => (await (await request.get("/__e2e/confirm-calls")).json()) as Record<string, unknown>[];
const panel = (page: Page) => page.getByRole("complementary", { name: "待確認" });
const toggle = (page: Page) => page.locator(".hdr").getByRole("button", { name: /^待確認 [0-9]+ 筆$/ });

test.beforeEach(async ({ page, request }) => {
  await request.get("/__e2e/reset");
  track(page);
});
test.use({ actionTimeout: 5000 });
test.afterAll(async ({ request }) => {
  await request.get("/__e2e/reset");
  await request.get("/__e2e/approvals?reset=1");
});

test("任何頁面都能打開；分組、同意、之後再說、移回與找回", async ({ page, request }) => {
  await seed(request);
  const done = await guard(page);
  await login(page);
  await expect(toggle(page)).toHaveAccessibleName("待確認 5 筆");
  await toggle(page).click();
  const p = panel(page);
  await expect(p.getByRole("heading", { level: 2 })).toBeFocused();
  await expect(p.locator(".cf-group")).toHaveCount(3);
  await expect(p.getByText("其他對話")).toHaveCount(0);
  await expect(p.getByText("<img src=x>")).toBeVisible();
  await p.getByRole("button", { name: "同意：閒置多久要重新登入？" }).click();
  await expect(p.locator("#cf-31")).toHaveCount(0);
  await expect(toggle(page)).toHaveAccessibleName("待確認 4 筆");
  await p.getByRole("button", { name: "之後再說：測試資料放哪裡？" }).click();
  await p.getByRole("tab", { name: "之後再說 2" }).click();
  await p.getByRole("button", { name: "移回未回答：測試資料放哪裡？" }).click();
  await expect(p.locator("#cf-33")).toHaveCount(0);
  await p.getByRole("tab", { name: "已處理" }).click();
  await expect(p.locator("#cf-31")).toContainText("已同意");
  await expect(p.locator("#cf-38")).toContainText("規格已寫明");
  await p.getByRole("button", { name: "找回：要不要分頁？" }).click();
  await expect(toggle(page)).toHaveAccessibleName("待確認 5 筆");
  expect(await calls(request)).toEqual([
    { ids: [31], action: "agree" },
    { ids: [33], action: "later" },
    { ids: [33], action: "reopen" },
    { ids: [38], action: "reopen" },
  ]);
  // Esc 關閉
  await p.getByRole("heading", { level: 2 }).focus();
  await page.keyboard.press("Escape");
  await expect(p).toHaveCount(0);
  await done();
});

test("對話頁：這段對話在前；同一段對話的修改一次送出，可取消；全部同意不含寫了修改的", async ({ page, request }) => {
  const { main } = await seed(request);
  const done = await guard(page);
  await login(page);
  await page.goto(`/#/chats/${main}`);
  // 對話中的一行：點了開啟那一筆
  await page.getByRole("button", { name: "記下待確認：舊 API 的錯誤格式要不要保留？" }).click();
  const p = panel(page);
  await expect(p.locator("#cf-32")).toBeFocused();
  await expect(p.getByRole("heading", { name: "這段對話 3" })).toBeVisible();
  await expect(p.getByRole("heading", { name: "其他對話 2" })).toBeVisible();
  await p.getByRole("button", { name: "改成…：閒置多久要重新登入？" }).click();
  await expect(p.getByRole("textbox")).toBeFocused();
  await page.keyboard.type("60 分鐘，管理者維持 30");
  // 打字中的 Esc 不關閉；關閉、換頁再回來，打到一半的還在
  await page.keyboard.press("Escape");
  await p.getByRole("button", { name: "關閉待確認" }).click();
  await page.goto("/#/approvals");
  await toggle(page).click();
  await expect(p.getByRole("textbox")).toHaveValue("60 分鐘，管理者維持 30");
  await page.goto(`/#/chats/${main}`);
  await p.getByRole("button", { name: "全部同意" }).click();
  await expect(p.locator("#cf-32")).toHaveCount(0);
  await expect(p.locator("#cf-33")).toHaveCount(0);
  await p.getByRole("button", { name: "送出 1 筆修改" }).click();
  await expect(p.locator("#cf-31")).toContainText("等這段對話的回合結束、核准處理完就送出");
  await p.getByRole("button", { name: "取消送出：閒置多久要重新登入？" }).click();
  await expect(p.locator("#cf-31")).toContainText("60 分鐘，管理者維持 30");
  // 寫過修改的不算在「全部同意」
  await expect(p.getByRole("button", { name: "全部同意" })).toHaveCount(0);
  // 再打開時帶入上次寫的
  await p.getByRole("button", { name: "改成…：閒置多久要重新登入？" }).click();
  await expect(p.getByRole("textbox")).toHaveValue("60 分鐘，管理者維持 30");
  await expect(p.getByRole("button", { name: "送出 1 筆修改" })).toBeVisible();
  // 失敗：草稿還原、顯示原因
  await p.getByRole("textbox").fill("失敗");
  await p.getByRole("button", { name: "送出 1 筆修改" }).click();
  await expect(page.locator("#toasts, .msgbar").getByText("原對話不能再送")).toBeVisible();
  await expect(p.getByRole("textbox")).toHaveValue("失敗");
  const sent = await calls(request);
  expect(sent[0]).toEqual({ ids: [32, 33], action: "agree" });
  expect(sent[1]).toEqual({ items: [{ id: 31, text: "60 分鐘，管理者維持 30" }], reopen: false });
  await done();
});

test("側欄沒關過就送出再取消：看得到寫過的內容，不是空的輸入框", async ({ page, request }) => {
  await seed(request);
  await login(page);
  await toggle(page).click();
  const card = panel(page).locator("#cf-31");
  await card.getByRole("button", { name: /^改成…/ }).click();
  await card.getByRole("textbox").fill("60 分鐘");
  await panel(page).getByRole("button", { name: "送出 1 筆修改" }).click();
  await card.getByRole("button", { name: /^取消送出/ }).click();
  await expect(card.getByRole("button", { name: /^同意/ })).toBeVisible();
  await expect(card.getByRole("textbox")).toHaveCount(0);
  await expect(card.locator(".cf-ans")).toHaveText("60 分鐘");
});

test("和 Thread 面板、右分割一次只開一個", async ({ page, request }) => {
  const { main, thread } = await seed(request);
  await login(page);
  await page.goto(`/#/chats/${main}?side=${thread}`);
  await expect(page.locator("#ch-side")).toBeVisible();
  await toggle(page).click();
  await expect(panel(page)).toBeVisible();
  await expect(page.locator("#ch-side")).toHaveCount(0);
  await expect(page.locator(".co-board")).toHaveCount(0);
  await expect(page).toHaveURL(new RegExp(`#/chats/${main}$`));
  await page.locator(".hdr").getByRole("link", { name: /待核准/ }).click();
  await expect(panel(page)).toHaveCount(0);
  await expect(page.locator("#ch-side")).toBeVisible();
  // 核准卡列出還沒回答的 (含 Thread 的、之後再說的)，點了換成側欄
  const card = page.locator(".ap-card", { hasText: "uran/fix-session" });
  await expect(card.getByText("還有 4 筆待確認")).toBeVisible();
  await card.getByRole("button", { name: "先看待確認" }).click();
  await expect(panel(page).locator("#cf-31")).toBeFocused();
  await expect(page.locator("#ch-side")).toHaveCount(0);
  // 總覽的待核准清單也標出來
  await page.goto("/#/overview");
  const row = page.locator('.ov-aplist li[data-row="90"]');
  await expect(row.getByRole("img", { name: /^待確認 4 筆還沒回答或修改還沒送到：閒置多久/ })).toBeVisible();
  // 總覽開著的側邊欄不蓋住待確認 (按得到)；窄螢幕也一樣
  await page.goto("/#/?task=12");
  await expect(page.locator(".ov-split > .blade")).toBeVisible();
  const later = panel(page).locator("#cf-31").getByRole("button", { name: /^之後再說/ });
  await later.click({ trial: true });
  await page.setViewportSize({ width: 390, height: 800 });
  await expect(panel(page)).toHaveCount(0);
  await page.locator(".hdr-cf").click();
  await later.click({ trial: true });
  // 平板寬度開著右分割：收起右分割，側欄留著
  await page.keyboard.press("Escape");
  await page.setViewportSize({ width: 900, height: 800 });
  await page.goto(`/#/chats/${main}`);
  await page.getByRole("button", { name: "收合導覽" }).click();
  await page.goto(`/#/chats/${main}?side=approvals`);
  await expect(page.locator("#ch-side")).toBeVisible();
  await page.locator(".hdr-cf").click();
  await expect(page).toHaveURL(new RegExp(`#/chats/${main}$`));
  await later.click({ trial: true });
  // 同一頁換了篩選也算換頁
  await page.goto("/#/tasks");
  await page.locator(".hdr-cf").click();
  await expect(panel(page)).toBeVisible();
  await page.locator(".hdr").getByRole("link", { name: /失敗/ }).click();
  await expect(panel(page)).toHaveCount(0);
  await page.goto(`/#/chats/${main}`);
  await page.locator(".hdr-cf").click();
  // 平板寬度：蓋滿，不把內容擠成一條
  await page.setViewportSize({ width: 768, height: 800 });
  await later.click({ trial: true });
  expect((await panel(page).boundingBox())!.width).toBe(768);
  await page.keyboard.press("Escape");
  await expect(panel(page)).toHaveCount(0);
});

test("側欄佔去寬度時點 Thread：換成右分割，不離開對話", async ({ page, request }) => {
  const { main, thread } = await seed(request);
  await page.setViewportSize({ width: 1200, height: 800 });
  await login(page);
  await page.goto(`/#/chats/${main}`);
  await toggle(page).click();
  await expect(panel(page)).toBeVisible();
  await page.locator(`#main a[href*="side=${thread}"]`).first().click();
  await expect(page.locator("#ch-side")).toBeVisible();
  await expect(panel(page)).toHaveCount(0);
  await expect(page).toHaveURL(new RegExp(`#/chats/${main}\\?side=${thread}$`));
});

test("封存的先說明再送；刪除的選 Agent 開新對話；不受信任的只留紀錄", async ({ page, request }) => {
  await request.get("/__e2e/confirmations?closed=1");
  await login(page);
  await toggle(page).click();
  const p = panel(page);
  await p.getByRole("button", { name: "改成…：閒置多久要重新登入？" }).click();
  await p.getByRole("textbox").fill("60 分鐘");
  await p.getByRole("button", { name: "送出 1 筆修改" }).click();
  const d = page.getByRole("dialog", { name: "取消封存並送出" });
  await expect(d).toContainText("送出會先取消封存");
  await expect(d).toContainText("#12 已結束，一併重新開啟");
  await d.getByRole("button", { name: "取消", exact: true }).click();
  expect(await calls(request)).toEqual([]);
  await p.getByRole("button", { name: "送出 1 筆修改" }).click();
  await d.getByRole("button", { name: "取消封存並送出" }).click();
  await expect(d).toBeHidden();
  // 已刪除
  await expect(p.locator("#cf-35")).toContainText("只留紀錄");
  await expect(p.getByRole("button", { name: "改成…：外部留言要不要回？" })).toHaveCount(0);
  await p.getByRole("button", { name: "改成…：Draft 的 MR 要不要審？" }).click();
  await p.locator("#cf-34").getByRole("textbox").fill("要審");
  await p.getByRole("button", { name: "送出 1 筆修改" }).click();
  const n = page.getByRole("dialog", { name: "帶進新對話" });
  await n.getByRole("combobox", { name: "Agent" }).click();
  // 已從設定移除的 Agent 不能選
  await expect(page.getByRole("option", { name: "old-bot" })).toHaveCount(0);
  await page.getByRole("option", { name: "reviewer", exact: true }).click();
  await n.getByRole("button", { name: "開新對話並送出" }).click();
  await expect(page.getByRole("link", { name: "開啟對話" })).toBeVisible();
  expect(await calls(request)).toEqual([
    { items: [{ id: 31, text: "60 分鐘" }], reopen: true },
    { items: [{ id: 34, text: "要審" }], reopen: false, agent: "reviewer" },
  ]);
});

test("窄螢幕蓋滿畫面，關閉後回到原本的頁面；按鈕夠大、沒有左右捲動", async ({ page, request }) => {
  const { main } = await seed(request);
  await page.setViewportSize({ width: 375, height: 700 });
  await login(page);
  await page.goto(`/#/chats/${main}`);
  await toggle(page).click();
  const p = panel(page);
  await expect.poll(async () => (await p.boundingBox())?.width).toBe(375);
  await expect(page.locator("#main")).toHaveAttribute("inert", "");
  for (const b of await p.locator("button:visible").all()) expect((await b.boundingBox())!.height).toBeGreaterThanOrEqual(43);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await p.getByRole("button", { name: "關閉待確認" }).click();
  await expect(p).toHaveCount(0);
  await expect(page).toHaveURL(new RegExp(`#/chats/${main}$`));
  // 換頁時關閉
  await toggle(page).click();
  await p.getByRole("link", { name: /匯出 CSV$/ }).first().click();
  await expect(p).toHaveCount(0);
  await settle(page);
});
