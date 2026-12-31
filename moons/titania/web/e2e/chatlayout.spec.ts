// 對話的版面與輸入 (docs/web/screens.md「對話」)：清單的捲動、右分割、權限詢問的按鈕、草稿、貼底捲動

import { expect, test, type Page } from "@playwright/test";

const MAIN = "00000000-0000-4000-8000-000000000001";
const WAITING = "00000000-0000-4000-8000-000000000002";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/delay?clear=1");
  await request.get("/__e2e/reset");
});

test("全部對話：展開很多已封存時，未封存的仍看得到，已封存可以捲到最後一段", async ({ page, request }) => {
  await request.get("/__e2e/archived?n=40");
  await login(page);
  await page.goto("/#/chats");
  const main = page.locator("main");
  await main.getByRole("button", { name: /^已封存/ }).click();
  const open = main.getByRole("list", { name: "對話", exact: true });
  expect((await open.boundingBox())!.height).toBeGreaterThan(40);
  await expect(open.getByRole("link")).toBeInViewport();
  const last = main.getByRole("list", { name: "已封存的對話" }).getByRole("link").last();
  await last.scrollIntoViewIfNeeded();
  await expect(last).toBeInViewport();
});

test("側欄：存下的寬度放不下時對話至少留 360px", async ({ page, request }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await request.get("/__e2e/coordinator");
  await page.addInitScript(() => localStorage.setItem("uran.chats.side", "960"));
  await login(page);
  await page.goto(`/#/chats/${MAIN}?side=${WAITING}`);
  await expect(page.getByRole("region", { name: "Thread" })).toBeVisible();
  expect((await page.getByRole("region", { name: "對話", exact: true }).boundingBox())!.width).toBeGreaterThanOrEqual(360);
});

for (const [name, width, path] of [
  ["右分割", 1440, `/#/chats/${MAIN}?side=${WAITING}`],
  ["手機", 360, `/#/chats/${WAITING}`],
] as const) {
  test(`權限詢問的按鈕不溢出、對話沒有橫向捲軸：${name}`, async ({ page, request }) => {
    await page.setViewportSize({ width, height: 800 });
    await request.get("/__e2e/coordinator?grantable=1");
    await login(page);
    await page.goto(path);
    const ask = page.getByRole("region", { name: "權限詢問" }).last();
    const buttons = ask.locator(".ch-permit-a .btn");
    await expect(buttons).toHaveCount(5);
    for (const b of await buttons.all()) {
      const r = await b.evaluate((e) => {
        const range = document.createRange();
        range.selectNodeContents(e);
        const t = range.getBoundingClientRect();
        const box = e.getBoundingClientRect();
        return { lines: t.height, inside: t.left >= box.left && t.right <= box.right && t.top >= box.top && t.bottom <= box.bottom };
      });
      expect(r.inside).toBe(true);
      expect(r.lines).toBeLessThan(24);
    }
    const body = page.locator(".ch-body").last();
    expect(await body.evaluate((e) => e.scrollWidth - e.clientWidth)).toBe(0);
    // ⓘ 的說明完整顯示在畫面內
    await ask.locator(".set-info-btn").focus();
    const tip = (await page.locator(".tip-layer").boundingBox())!;
    const view = page.viewportSize()!;
    expect(tip.x).toBeGreaterThanOrEqual(0);
    expect(tip.x + tip.width).toBeLessThanOrEqual(view.width);
    expect(tip.y).toBeGreaterThanOrEqual(0);
    expect(tip.y + tip.height).toBeLessThanOrEqual(view.height);
  });
}

test("展開長內容的「顯示全部」不折行；「⋯」接在標題後面，停止在送出的位置", async ({ page }) => {
  await login(page);
  await page.goto("/#/chats/new");
  await page.getByRole("textbox", { name: "第一句" }).fill("長輸出");
  await page.keyboard.press("Enter");
  const all = page.getByRole("button", { name: "顯示全部" });
  await expect(all).toBeVisible();
  expect((await all.boundingBox())!.width).toBeGreaterThan(48);
  const head = page.locator(".ch-head");
  const title = (await head.locator(".ch-title").boundingBox())!;
  const more = (await head.getByRole("button", { name: "對話操作" }).boundingBox())!;
  expect(Math.abs(title.y + title.height / 2 - more.y - more.height / 2)).toBeLessThanOrEqual(1);
  expect(more.x - title.x - title.width).toBeLessThanOrEqual(12);
  await expect(head.getByRole("button", { name: "停止" })).toHaveCount(0);
});

test("手機：Agent 的 CLAUDE.md 編輯區不超出螢幕", async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 800 });
  await login(page);
  await page.goto("/#/agents/main?section=claude");
  const area = page.getByRole("textbox", { name: "CLAUDE.md" });
  await expect(area).toBeVisible();
  const box = (await area.boundingBox())!;
  expect(box.x + box.width).toBeLessThanOrEqual(360);
  const save = (await page.getByRole("button", { name: "儲存 CLAUDE.md" }).boundingBox())!;
  expect(save.x + save.width).toBeLessThanOrEqual(360);
});

test("草稿：換頁再回來還在；送出期間打的下一句留著，送出失敗時還原；長文字自動折行時輸入框變高", async ({ page, request }) => {
  await request.get("/__e2e/coordinator");
  await login(page);
  const chat = "/#/chats/00000000-0000-4000-8000-000000000008";
  await page.goto("/#/chats/new");
  const first = page.getByRole("textbox", { name: "第一句" });
  await first.fill("新對話的草稿");
  await page.goto(chat);
  const box = page.getByRole("textbox", { name: "下一句" });
  await expect(box).toHaveValue("");
  const one = (await box.boundingBox())!.height;
  await box.fill("很長的一段話".repeat(60));
  expect((await box.boundingBox())!.height).toBeGreaterThan(one + 40);
  await box.fill("字\n".repeat(40));
  expect((await box.boundingBox())!.height).toBeLessThanOrEqual(228);
  await box.fill("寫到一半");
  await page.goto("/#/tasks");
  await expect(page.locator("main h1")).toHaveText("任務");
  await page.goto("/#/chats/new");
  await expect(first).toHaveValue("新對話的草稿");
  await page.goto(chat);
  await expect(box).toHaveValue("寫到一半");
  // 送出中接著打字
  let ok = false;
  await page.route("**/api/chats/send", async (r) => {
    await new Promise((f) => setTimeout(f, 600));
    await (ok ? r.fulfill({ json: {} }) : r.fulfill({ status: 409, json: { error: "x" } }));
  });
  await box.press("Enter");
  await expect(box).toHaveValue("");
  await box.pressSequentially("下一句");
  const out = page.locator(".ch-out");
  await expect(out).toContainText("沒有送出");
  await out.getByRole("button", { name: "取回" }).click();
  await expect(box).toHaveValue("寫到一半\n下一句");
  ok = true;
  await box.fill("這句");
  await box.press("Enter");
  await box.pressSequentially("再一句");
  await page.waitForTimeout(800);
  await expect(box).toHaveValue("再一句");
});

/** 離底部的距離 */
const gap = (page: Page) => page.locator(".ch-body").evaluate((e) => Math.round(e.scrollHeight - e.scrollTop - e.clientHeight));

test("貼底捲動：輸入區變高、視窗變矮時仍在底部；往上看時不捲，標出新內容；送出後回到最新", async ({ page }) => {
  await login(page);
  await page.goto("/#/chats/new");
  await page.getByRole("textbox", { name: "第一句" }).fill("很多內容");
  await page.keyboard.press("Enter");
  await expect(page.getByText("第 40 則", { exact: true })).toBeVisible();
  const box = page.getByRole("textbox", { name: "下一句" });
  await box.fill("字\n".repeat(9));
  await expect.poll(() => gap(page)).toBeLessThanOrEqual(1);
  await page.setViewportSize({ width: 1280, height: 480 });
  await expect.poll(() => gap(page)).toBeLessThanOrEqual(1);
  await box.fill("");
  const latest = page.locator(".ch-latest .btn");
  await expect(latest).toHaveCount(0);
  // 往上看
  await page.locator(".ch-body").hover();
  await page.mouse.wheel(0, -600);
  await expect(latest).toBeVisible();
  const at = await page.locator(".ch-body").evaluate((e) => e.scrollTop);
  await expect(latest).toHaveText("有新內容");
  expect(await page.locator(".ch-body").evaluate((e) => e.scrollTop)).toBe(at);
  await latest.click();
  await expect(latest).toHaveCount(0);
  await expect.poll(() => gap(page)).toBeLessThanOrEqual(1);
  // 回合結束後往上看，送出下一句：捲到自己的訊息
  // (假資料有一筆待核准的卡片接在最後，放得下才看得到回覆)
  await expect(page.locator(".ch-ended")).toBeVisible({ timeout: 10_000 });
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.mouse.wheel(0, -600);
  await expect(latest).toHaveText("回到最新");
  await box.fill("下一句");
  await box.press("Enter");
  await expect(page.getByText("已處理：下一句")).toBeInViewport();
  await expect(latest).toHaveCount(0);
  // 螢幕閱讀器：新內容在 log 內讀出
  await expect(page.getByRole("log", { name: "訊息" })).toHaveAttribute("aria-live", "polite");
});

test("展開內容時停在原處，不捲到底", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 600 });
  await login(page);
  await page.goto("/#/chats/new");
  await page.getByRole("textbox", { name: "第一句" }).fill("長輸出");
  await page.keyboard.press("Enter");
  const all = page.getByRole("button", { name: "顯示全部" });
  await expect(all).toBeInViewport();
  const at = await page.locator(".ch-body").evaluate((e) => e.scrollTop);
  await all.click();
  await expect(page.getByRole("button", { name: "收合", exact: true })).toBeAttached();
  await page.waitForTimeout(200);
  expect(await page.locator(".ch-body").evaluate((e) => e.scrollTop)).toBe(at);
  await expect(page.locator(".ch-latest .btn")).toHaveText("等你回答");
});

test("權限詢問寫出命中的掃描規則", async ({ page, request }) => {
  await request.get("/__e2e/coordinator?scan=1");
  await login(page);
  await page.goto(`/#/chats/${WAITING}`);
  const ask = page.getByRole("region", { name: "權限詢問" }).last();
  await expect(ask).toContainText("命中掃描規則：「我的 Email」指令 第 1 行，第 10–23 字");
});

test("權限詢問的延長選項：送出中只有按下的那顆轉圈，說明列出各選項的範圍", async ({ page, request }) => {
  await request.get("/__e2e/coordinator?grantable=1");
  await login(page);
  await page.goto(`/#/chats/${WAITING}`);
  const ask = page.getByRole("region", { name: "權限詢問" }).last();
  await expect(ask.locator(".set-info-tip")).toContainText("這個 Agent 的所有對話");
  await request.get("/__e2e/delay?method=POST&path=/api/chats/permit&ms=1500");
  const hour = ask.getByRole("button", { name: "允許 1 小時" });
  await hour.click();
  await expect(hour).toHaveAttribute("aria-busy", "true");
  await expect(ask.locator(".ch-permit-a [aria-busy]")).toHaveCount(1);
});

test("開啟已刪除的對話：說明原因並可回到全部對話", async ({ page }) => {
  await login(page);
  await page.goto("/#/chats/20000000-0000-4000-8000-000000000001");
  const pane = page.getByRole("region", { name: "對話", exact: true });
  await expect(pane.getByRole("alert")).toContainText("找不到對話");
  await expect(pane.getByRole("heading")).toHaveText("對話");
  await pane.getByRole("link", { name: "全部對話" }).click();
  await expect(page).toHaveURL(/#\/chats$/);
});

test("新增對話：Agent 清單讀取失敗時可重試；沒有 Agent 時連到新增", async ({ page }) => {
  // 即時更新會送來 Agent 清單：登入前就攔下
  await page.route("**/api/stream", (r) => r.abort());
  // 登入後的畫面也讀 Agent 清單：等它讀完再攔截，新對話才不會共用那一次的結果
  const loaded = page.waitForResponse("**/api/agents");
  await login(page);
  await (await loaded).finished();
  let mode: "fail" | "none" | "ok" = "fail";
  await page.route("**/api/agents", (r) => (mode === "fail" ? r.fulfill({ status: 503, json: { error: "busy" } }) : mode === "none" ? r.fulfill({ json: [] }) : r.continue()));
  await page.goto("/#/chats/new");
  const pane = page.getByRole("region", { name: "新對話" });
  await expect(pane.getByRole("alert")).toContainText("busy");
  mode = "none";
  await pane.getByRole("button", { name: "重試" }).click();
  await expect(pane.getByRole("link", { name: "新增 Agent" })).toHaveAttribute("href", "#/agents");
  mode = "ok";
  await page.reload();
  await expect(pane.locator(".ch-hello")).toContainText("要 main 做什麼？");
});

test("多個視窗：在一個視窗看過的對話，另一個視窗也不再標未讀，之後存回也不蓋掉；篩選的 Agent 不存在時列出全部", async ({ page, context, request }) => {
  await request.get("/__e2e/coordinator");
  // 基準在很久以前：閒置的對話都是未讀
  await page.addInitScript(() => {
    if (localStorage.getItem("uran.chats.seen") === null) localStorage.setItem("uran.chats.seen", '{"base":1,"ids":{}}');
    localStorage.setItem("uran.nav.agent", "gone");
  });
  await login(page);
  const row = (p: Page, title: string) => p.locator(".navc-row", { hasText: title });
  await expect(row(page, "整理 API 文件")).toHaveClass(/unread/);
  const other = await context.newPage();
  await other.goto("/#/chats/00000000-0000-4000-8000-000000000009");
  await expect(other.locator(".ch-title").first()).toHaveText("整理 API 文件");
  await expect(row(page, "整理 API 文件")).not.toHaveClass(/unread/);
  await row(page, "一般對話").click();
  await expect(row(page, "一般對話")).toHaveClass(/ on/);
  // 讀到對話才記為看過
  await expect(page.locator(".ch-title").first()).toContainText("一般對話");
  await page.goto("/#/tasks");
  await page.reload();
  await expect(row(page, "一般對話")).toBeVisible();
  await expect(row(page, "整理 API 文件")).not.toHaveClass(/unread/);
  await expect(row(page, "一般對話")).not.toHaveClass(/unread/);
});

test("捲軸平時淡出：滑鼠移到對話或捲動時才顯示，跟著新內容時不顯示", async ({ page }) => {
  await login(page);
  await page.goto("/#/chats/new");
  await page.getByRole("textbox", { name: "第一句" }).fill("很多內容");
  await page.keyboard.press("Enter");
  await expect(page.getByText("第 40 則", { exact: true })).toBeVisible();
  const body = page.locator(".ch-body");
  const hidden = /^rgba\(0, 0, 0, 0\) /;
  // 滑鼠在對話外；剛才自動捲到底不算
  await page.mouse.move(5, 5);
  await expect(body).toHaveCSS("scrollbar-color", hidden);
  await expect(body).not.toHaveAttribute("data-scrolling");
  await body.hover();
  await expect(body).not.toHaveCSS("scrollbar-color", hidden);
  await page.mouse.move(5, 5);
  await expect(body).toHaveCSS("scrollbar-color", hidden);
  // 鍵盤捲動
  await body.focus();
  await page.keyboard.press("PageUp");
  await expect(body).toHaveAttribute("data-scrolling");
  await expect(body).not.toHaveCSS("scrollbar-color", hidden);
  await expect(body).toHaveCSS("scrollbar-color", hidden);
});

test("有計畫進度的頭像：圖示的大小與沒有進度的相同", async ({ page, request }) => {
  const { main } = (await (await request.get("/__e2e/coordinator")).json()) as { main: string };
  await login(page);
  await page.goto(`/#/chats/${main}`);
  const nav = page.getByRole("navigation", { name: "主要" });
  await expect(nav.locator(".av-prog .av").first()).toBeVisible();
  const [plain, prog] = await nav.evaluate((el) => {
    const icon = [...el.querySelectorAll(".av.av-sm")].find((a) => !a.closest(".av-prog") && a.querySelector("svg"))!.querySelector("svg")!;
    const at = el.querySelector(".av-prog .av")!;
    at.replaceChildren(icon.cloneNode(true));
    return [icon, at.querySelector("svg")!].map((s) => s.getBoundingClientRect().width);
  });
  expect(plain).toBeGreaterThan(0);
  expect(prog).toBe(plain);
});
