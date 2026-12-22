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

test("右分割：存下的寬度放不下時主對話至少留 480px", async ({ page, request }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await request.get("/__e2e/coordinator");
  await page.addInitScript(() => localStorage.setItem("uran.chats.side", "960"));
  await login(page);
  await page.goto(`/#/chats/${MAIN}?side=${WAITING}`);
  await expect(page.getByRole("region", { name: "Thread" })).toBeVisible();
  expect((await page.getByRole("region", { name: "對話", exact: true }).boundingBox())!.width).toBeGreaterThanOrEqual(480);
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
    // ⓘ 的說明完整顯示在對話區內
    await ask.locator(".set-info-btn").focus();
    const tip = (await ask.locator(".set-info-tip").boundingBox())!;
    const box = (await body.boundingBox())!;
    expect(tip.x).toBeGreaterThanOrEqual(box.x);
    expect(tip.x + tip.width).toBeLessThanOrEqual(box.x + box.width);
    expect(tip.y).toBeGreaterThanOrEqual(box.y);
  });
}

test("展開長內容的「顯示全部」不折行；「⋯」與其他按鈕同一排", async ({ page }) => {
  await login(page);
  await page.goto("/#/chats/new");
  await page.getByRole("textbox", { name: "第一句" }).fill("長輸出");
  await page.keyboard.press("Enter");
  const all = page.getByRole("button", { name: "顯示全部" });
  await expect(all).toBeVisible();
  expect((await all.boundingBox())!.width).toBeGreaterThan(48);
  const head = page.locator(".ch-head");
  const stop = (await head.getByRole("button", { name: "停止" }).boundingBox())!;
  const more = (await head.getByRole("button", { name: "對話操作" }).boundingBox())!;
  expect(Math.abs(stop.y + stop.height / 2 - more.y - more.height / 2)).toBeLessThanOrEqual(1);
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
  await expect(box).toHaveValue("寫到一半\n下一句");
  ok = true;
  await box.fill("這句");
  await box.press("Enter");
  await box.pressSequentially("再一句");
  await page.waitForTimeout(800);
  await expect(box).toHaveValue("再一句");
});
