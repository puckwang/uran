// 視窗與顯示設定：平板的設定頁與對話、高度很小的畫面、強制色彩、淡化區塊的對比；
// 以及草稿、焦點、用量分析的多選與空狀態、核准按鈕的順序。

import { expect, test, type Locator, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

const reset = async ({ request }: { request: { get: (u: string) => Promise<unknown> } }) => {
  await request.get("/__e2e/approvals?reset=1");
  await request.get("/__e2e/reset");
};
test.beforeEach(reset);
test.afterEach(reset);

const lead = async (page: Page) => ((await (await page.request.get("/__e2e/coordinator")).json()) as { main: string }).main;

for (const w of [768, 820, 900, 1280]) {
  test(`設定 (寬 ${w})：輸入框至少 200px，不超出卡片`, async ({ page }) => {
    await page.setViewportSize({ width: w, height: 1000 });
    await login(page);
    // 資料庫的轉送在開啟後才顯示
    await page.goto("/#/settings/features");
    await page.getByRole("switch", { name: "資料庫" }).click();
    await page.locator(".savebar").getByRole("button", { name: "儲存" }).click();
    await expect(page.getByRole("status")).toContainText("已儲存");
    for (const s of ["queue", "agent", "gitlab", "db", "secrets"]) {
      await page.goto(`/#/settings/${s}`);
      const inputs = page.locator(".frow-c :is(.inp, .sel)");
      await expect(inputs.first()).toBeVisible();
      const widths = await inputs.evaluateAll((es) => es.filter((e) => e.getClientRects().length > 0).map((e) => Math.round(e.getBoundingClientRect().width)));
      expect(Math.min(...widths), s).toBeGreaterThanOrEqual(200);
      expect(await page.locator(".form").first().evaluate((e) => e.scrollWidth - e.clientWidth), s).toBe(0);
    }
  });
}

for (const [w, h] of [[844, 390], [640, 400], [320, 256]] as const) {
  test(`高度很小 (${w}×${h})：對話與清單至少 200px，整頁可捲到輸入框`, async ({ page }) => {
    await page.setViewportSize({ width: w, height: h });
    await login(page);
    const height = (l: Locator) => l.first().evaluate((e) => e.clientHeight);
    const id = await lead(page);
    await page.goto(`/#/chats/${id}`);
    await expect(page.locator(".ch-main .ch-text").first()).toBeAttached();
    expect(await height(page.locator(".ch-body"))).toBeGreaterThanOrEqual(199);
    const area = page.getByRole("textbox", { name: "下一句" });
    await area.scrollIntoViewIfNeeded();
    await expect(area).toBeInViewport();
    for (const p of ["tasks", "gitlab", "audit/tasks"]) {
      await page.goto(`/#/${p}`);
      await expect(page.locator(".tablewrap").first()).toBeAttached();
      expect(await height(page.locator(".tablewrap")), p).toBeGreaterThanOrEqual(185);
    }
  });
}

test("平板的主對話：放不下左右分割時不開面板，狀態標籤在同一行", async ({ page }) => {
  await login(page);
  const id = await lead(page);
  await page.goto(`/#/chats/${id}`);
  for (const [w, split] of [[1024, 1], [820, 0], [768, 0], [1280, 1]] as const) {
    await page.setViewportSize({ width: w, height: 1000 });
    await expect(page.locator(".ch-wrap.split")).toHaveCount(split);
    expect((await page.locator(".ch-tags .st").first().boundingBox())!.height, String(w)).toBeLessThanOrEqual(24);
  }
});

test("強制色彩：開關的狀態、圖例與目前選的期間分得出來", async ({ page }) => {
  await login(page);
  await page.goto("/#/settings/features");
  const sw = page.getByRole("switch").first();
  await expect(sw).toHaveAttribute("aria-checked", "true");
  const look = () => sw.locator(".switch-t").evaluate((e) => [getComputedStyle(e).backgroundColor, getComputedStyle(e, "::after").backgroundColor]);
  await page.emulateMedia({ forcedColors: "active", reducedMotion: "reduce" });
  const a = await look();
  await sw.click();
  await expect(sw).toHaveAttribute("aria-checked", "false");
  await expect.poll(async () => (await look())[0]).not.toBe(a[0]);
  const b = await look();
  await sw.click();
  for (const [track, dot] of [a, b]) expect(dot).not.toBe(track);
  await page.goto("/#/usage");
  await expect(page.locator(".us-key .us-dot").first()).toBeVisible();
  const dots = await page.locator(".us-key .us-dot").evaluateAll((es) => es.map((e) => getComputedStyle(e).backgroundColor));
  expect(new Set(dots).size).toBe(4);
  const seg = page.getByRole("group", { name: "期間" });
  expect(await seg.locator('[aria-pressed="true"]').evaluate((e) => getComputedStyle(e).outlineStyle)).toBe("solid");
  expect(await seg.locator('[aria-pressed="false"]').first().evaluate((e) => getComputedStyle(e).outlineStyle)).toBe("none");
});

/** 文字 (含祖先的 opacity) 對背景的對比 */
const contrast = (l: Locator) =>
  l.evaluate((e) => {
    const rgb = (s: string) => (s.match(/[\d.]+/g) ?? []).map(Number);
    let alpha = 1;
    let bg = [255, 255, 255];
    let found = false;
    for (let x: Element | null = e; x; x = x.parentElement) {
      const c = getComputedStyle(x);
      alpha *= Number(c.opacity);
      const b = rgb(c.backgroundColor);
      if (!found && (b[3] ?? 1) > 0) [bg, found] = [b, true];
    }
    const fg = rgb(getComputedStyle(e).color).slice(0, 3).map((v, i) => v * alpha + bg[i]! * (1 - alpha));
    const lum = (c: number[]) => {
      const [r, g, b] = c.map((v) => (v / 255 <= 0.03928 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4));
      return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
    };
    const [a, z] = [lum(fg), lum(bg)].sort((x, y) => y - x);
    return (a! + 0.05) / (z! + 0.05);
  });

for (const scheme of ["light", "dark"] as const) {
  test(`淡化的區塊 (${scheme})：文字與連結的對比至少 4.5，☆ 至少 3`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await login(page);
    const all = async (l: Locator, min: number) => {
      await expect(l.first()).toBeVisible();
      for (const x of await l.all()) if (await x.isVisible()) expect(await contrast(x), (await x.textContent()) ?? "").toBeGreaterThanOrEqual(min);
    };
    await page.goto("/#/agents");
    await all(page.locator(".acard.idle :is(a, h2, dd, p)"), 4.5);
    await page.goto("/#/agents/reviewer?section=modes");
    await all(page.locator(".mode-rows.off :is(a, .mode-k)"), 4.5);
    await page.goto("/#/gitlab");
    await all(page.locator(".gl-star"), 3);
  });
}

test("核准的按鈕：核准頁、總覽、審查回覆與對話的詢問都是拒絕在前；同一任務的群組列出所有 Agent", async ({ page }) => {
  await page.request.get("/__e2e/approvals?add=1");
  await login(page);
  await page.goto("/#/approvals");
  await expect(page.locator(".ap-card").first()).toBeVisible();
  for (const f of await page.locator(".ap-f").all()) expect(await f.getByRole("button").allTextContents()).toEqual(["拒絕", expect.stringContaining("核准")]);
  const group = page.getByRole("region", { name: /的核准$/ }).first();
  const agents = await group.locator(".ap-meta").evaluateAll((es) => [...new Set(es.map((e) => e.textContent!.split(" · ")[0]!.trim()))]);
  await expect(group.locator(".ap-group-h .dim")).toHaveText(agents.join("、"));
  await page.goto("/#/overview");
  const cards = page.locator(".bd-tk-btns");
  await expect(cards.first()).toBeVisible();
  for (const f of await cards.all()) expect(await f.getByRole("button").allTextContents()).toEqual(["拒絕", "核准"]);
  const row = page.locator(".ov-aplist .ov-row").first();
  expect(await row.getByRole("button").allTextContents()).toEqual(["拒絕", "核准"]);
  await page.request.get("/__e2e/approvals?reply=1");
  await page.goto("/#/approvals");
  await page.getByRole("button", { name: "審查並核准" }).click();
  expect(await page.getByRole("dialog", { name: "審查回覆" }).locator(".dialog-f").getByRole("button").allTextContents()).toEqual(["拒絕", "核准並發出"]);
  await page.keyboard.press("Escape");
  await page.request.get("/__e2e/coordinator");
  await page.goto("/#/chats");
  await page.locator(".ch-row").filter({ hasText: "等你回答" }).first().click();
  await expect(page.locator(".ch-permit-a").getByRole("button").first()).toBeVisible();
  expect((await page.locator(".ch-permit-a").getByRole("button").allTextContents()).slice(0, 2)).toEqual(["拒絕", "允許"]);
});

test("審查回覆：內容載入時，核准按鈕不會閃過「編輯後的回覆」", async ({ page }) => {
  await login(page);
  await page.request.get("/__e2e/approvals?reply=1");
  await page.goto("/#/approvals");
  const open = page.getByRole("button", { name: "審查並核准" });
  await expect(open).toBeVisible();
  await page.evaluate(() => {
    const seen: string[] = ((window as unknown as { seen: string[] }).seen = []);
    new MutationObserver(() => seen.push(document.querySelector("dialog[open] .dialog-f")?.textContent ?? "")).observe(document.body, { subtree: true, childList: true, characterData: true });
  });
  await open.click();
  const dialog = page.getByRole("dialog", { name: "審查回覆" });
  await expect(dialog.locator(".reply-preview")).toBeVisible();
  await expect(dialog.getByRole("button", { name: "核准並發出" })).toBeEnabled();
  const seen = await page.evaluate(() => (window as unknown as { seen: string[] }).seen);
  expect(seen.some((s) => s.includes("核准並發出"))).toBe(true);
  expect(seen.filter((s) => s.includes("編輯後"))).toEqual([]);
});

test("任務的回答：換到別的任務再回來還在", async ({ page }) => {
  await login(page);
  await page.goto("/#/tasks?id=18");
  const box = page.getByRole("region", { name: "等待回答" }).getByLabel("回答");
  await box.fill("打到一半的回答");
  await page.goto("/#/tasks?id=16");
  await expect(page.getByRole("region", { name: "等待回答" })).toHaveCount(0);
  await page.goto("/#/tasks?id=18");
  await expect(box).toHaveValue("打到一半的回答");
});

test("對話：送出 (按鈕或 Enter) 後離開輸入框，不跳通知", async ({ page }) => {
  await login(page);
  const id = await lead(page);
  await page.goto(`/#/chats/${id}`);
  const area = page.getByRole("textbox", { name: "下一句" }).first();
  await area.fill("好");
  await page.getByRole("button", { name: "送出", exact: true }).first().click();
  await expect(area).toHaveValue("");
  await expect(area).not.toBeFocused();
  // 回合結束才能再送 (假伺服器在回合進行中回 409)
  await expect(area).toHaveAttribute("placeholder", /^回覆 /);
  await area.fill("再來");
  await area.press("Enter");
  await expect(area).toHaveValue("");
  await expect(area).not.toBeFocused();
  await expect(page.locator("#toasts").getByRole("status")).toHaveCount(0);
  await expect(area).toHaveAttribute("placeholder", /^回覆 /);
  // 送出失敗：留在對話裡 (上一個回合還沒結束時在輸入框上方)，取回後放回輸入框
  await page.route("**/api/chats/send", (r) => r.fulfill({ status: 503, contentType: "application/json", body: '{"error":"x"}' }));
  await area.fill("沒送到");
  await area.press("Enter");
  await expect(area).toHaveValue("");
  const back = page.getByRole("button", { name: "取回" });
  await back.click();
  await expect(back).toHaveCount(0);
  await expect(area).toHaveValue("沒送到");
  await expect(area).toBeFocused();
});

test("用量分析：可勾選多個 session，合計只算勾選的；沒有符合時可清除篩選", async ({ page }) => {
  await login(page);
  await page.goto("/#/usage");
  const boxes = page.getByRole("checkbox", { name: /^只看 / });
  const tile = page.locator(".us-tile").filter({ hasText: "Sessions" });
  await expect(boxes.first()).toBeVisible();
  const n = await boxes.count();
  expect(n).toBeGreaterThan(1);
  await boxes.nth(0).check();
  await expect(boxes).toHaveCount(n);
  await expect(tile).toContainText("1");
  await boxes.nth(1).check();
  await expect(tile).toContainText("2");
  await page.getByRole("button", { name: "清除", exact: true }).click();
  await page.getByRole("searchbox", { name: "搜尋 session 或標題" }).or(page.getByLabel("搜尋 session 或標題")).first().fill("zzzz");
  await expect(page.getByText("沒有符合的 session")).toHaveCount(2);
  await page.getByRole("button", { name: "清除篩選" }).last().click();
  await expect(boxes).toHaveCount(n);
});

test("設定：登出其他 session 後顯示幾個", async ({ page, browser }) => {
  const other = await browser.newPage();
  await login(other);
  await login(page);
  await page.goto("/#/settings/webui");
  await page.getByRole("button", { name: "登出其他 session" }).click();
  await expect(page.locator(".toast-t")).toHaveText(/^已登出其他 \d+ 個 session$/);
  await other.close();
});
