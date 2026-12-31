// 回覆對話中的某一則 (docs/web/chats.md「回覆某一則」)

import { expect, test, type Page } from "@playwright/test";

async function open(page: Page, first: string) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  await page.goto("/#/chats/new");
  const pane = page.getByRole("region", { name: "新對話" });
  await pane.getByRole("textbox").fill(first);
  await pane.getByRole("textbox").press("Enter");
  await expect(page.locator(".ch-i-user")).toHaveCount(1);
}

const box = (page: Page) => page.locator("[data-composer] textarea");
const bar = (page: Page) => page.getByRole("group", { name: "正在回覆" });

async function say(page: Page, text: string) {
  await box(page).fill(text);
  await box(page).press("Enter");
}

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("回覆 Agent 的某一則：輸入框顯示對象，送出後引用在訊息上方，點了回到那一則", async ({ page }) => {
  const sent: { text: string; reply?: number }[] = [];
  page.on("request", (r) => r.url().endsWith("/api/chats/send") && sent.push(r.postDataJSON()));
  await open(page, "很多內容");
  await expect(page.getByText("回合結束，等你的下一句")).toBeVisible({ timeout: 15_000 });

  const target = page.locator(".ch-i-text", { hasText: /^第 3 則$/ });
  await target.getByRole("button", { name: "回覆", exact: true }).click();
  await expect(bar(page)).toContainText("第 3 則");
  await expect(box(page)).toBeFocused();
  await say(page, "這則再說清楚一點");
  await expect(bar(page)).toHaveCount(0);

  const mine = page.locator(".ch-i-user", { hasText: "這則再說清楚一點" });
  const quote = mine.getByRole("button", { name: /^回覆.*：第 3 則$/ });
  await expect(quote).toBeVisible();
  await expect(mine.locator(".ch-bubble")).toHaveText("這則再說清楚一點");
  expect(sent.at(-1)).toMatchObject({ text: "這則再說清楚一點", reply: expect.any(Number) });

  await expect(page.getByText(/^已處理：/)).toBeVisible();
  expect((await quote.boundingBox())!.y).toBeLessThan((await mine.locator(".ch-bubble").boundingBox())!.y);
  await expect(target).not.toBeInViewport();
  await quote.click();
  await expect(target).toBeInViewport();
  await expect(page.locator(".ch-spot", { hasText: /^第 3 則$/ })).toBeVisible();

  // 下一則不再帶回覆
  await say(page, "另一件事");
  await expect(page.locator(".ch-i-user", { hasText: "另一件事" })).toBeVisible();
  expect(sent.at(-1)).not.toHaveProperty("reply");
});

test("Agent 標示的回覆顯示引用；取消回覆後不帶對象", async ({ page }) => {
  await open(page, "標示");
  const answer = page.locator(".ch-i-text", { hasText: "先回答前面那個問題" });
  await expect(answer.getByRole("button", { name: "回覆你：標示" })).toBeVisible();

  await page.locator(".ch-i-user").getByRole("button", { name: "回覆", exact: true }).click();
  await expect(bar(page)).toContainText("你");
  await bar(page).getByRole("button", { name: "取消回覆" }).click();
  await expect(bar(page)).toHaveCount(0);
  await expect(box(page)).toBeFocused();
});

test("重新整理後，正在回覆的那一則跟著草稿回來；點引用不關閉側欄", async ({ page }) => {
  await open(page, "標示");
  await expect(page.locator(".ch-re")).toHaveCount(1);
  const id = /chats\/([0-9a-f-]+)/.exec(page.url())![1]!;
  await page.goto(`/#/chats/${id}?side=approvals`);
  await page.locator(".ch-re").click();
  await expect(page.locator(".ch-spot")).toBeVisible();
  expect(page.url()).toContain("side=approvals");
  await page.locator(".ch-i-text").first().getByRole("button", { name: "回覆", exact: true }).click();
  await box(page).fill("可以");
  // 暫存只在換新版重新整理時寫：以同樣的格式放進去
  await page.evaluate((id) => sessionStorage.setItem("uran.drafts", JSON.stringify({ owner: "uran", drafts: [[id, "可以"]], replies: [[id, { seq: 2, who: "agent", text: "先回答前面那個問題。" }]] })), id);
  await page.reload();
  await expect(box(page)).toHaveValue("可以");
  await expect(bar(page)).toContainText("先回答前面那個問題");
});

test("關閉「回覆訊息」：沒有回覆按鈕，以前的引用仍顯示", async ({ page, request }) => {
  await open(page, "標示");
  await expect(page.locator(".ch-re")).toHaveCount(1);
  await expect(page.locator(".ch-reply-btn").first()).toBeAttached();
  await request.get("/__e2e/config?key=web.reply&value=false");
  await page.reload();
  await expect(page.locator(".ch-re")).toHaveCount(1);
  await expect(page.locator(".ch-reply-btn")).toHaveCount(0);
});

test.describe("手機", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });
  test("長的引用只有一行，畫面不橫向捲動", async ({ page }) => {
    await open(page, `標示 ${"很長的一段話".repeat(20)}`);
    await expect(page.locator(".ch-re")).toBeVisible();
    await page.locator(".ch-i-user").getByRole("button", { name: "回覆", exact: true }).tap();
    await expect(bar(page)).toBeVisible();
    // 兩個圖示同一排、靠近
    for (const copy of await page.locator(".ch-copy").all()) {
      const [a, b] = [(await copy.locator(".ch-reply-btn svg").boundingBox())!, (await copy.locator(".copy-btn svg").boundingBox())!];
      expect(Math.abs(a.y - b.y)).toBeLessThan(2);
      expect(b.x - a.x).toBeGreaterThan(16);
      expect(b.x - a.x).toBeLessThan(32);
    }
    expect((await page.locator(".ch-re").boundingBox())!.height).toBeLessThan(40);
    expect((await bar(page).boundingBox())!.height).toBeLessThan(60);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBe(0);
    expect(await page.locator(".ch-i-user").evaluate((e) => {
      for (let p = e.parentElement; p; p = p.parentElement) if (/auto|scroll/.test(getComputedStyle(p).overflowY)) return p.scrollWidth - p.clientWidth;
      return 0;
    })).toBe(0);
  });
});
