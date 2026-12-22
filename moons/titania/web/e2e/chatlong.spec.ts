// 長對話：往上看舊內容時新訊息不移走正在看的；載入時不每頁重畫。

import { expect, test, type Page } from "@playwright/test";
import { settle, track } from "./settle";

async function open(page: Page, n: number) {
  track(page);
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  const { id } = (await (await page.request.get(`/__e2e/long?n=${n}`)).json()) as { id: string };
  await page.goto(`/#/chats/${id}`);
  await expect(page.getByText(`第 ${n} 則`)).toBeVisible();
  await settle(page);
}

/** 畫面上第一則看得到的訊息 */
const firstVisible = (page: Page) =>
  page.locator(".ch-body").evaluate((b) => {
    const top = b.getBoundingClientRect().top;
    return [...b.querySelectorAll(".ch-text p:first-child")].find((p) => p.getBoundingClientRect().top >= top)?.textContent ?? "";
  });

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("長對話：往上看時新訊息不移走正在看的內容，回到最新後只留最後的項目", async ({ page }) => {
  await open(page, 400);
  const body = page.locator(".ch-body");
  await body.hover();
  await body.evaluate((b) => (b.scrollTop = 300));
  await expect(page.getByRole("button", { name: "回到最新" })).toBeVisible();
  const seen = await firstVisible(page);
  expect(seen).toMatch(/^第 10\d 則/);
  await page.request.get("/__e2e/long?push=40");
  await expect(page.getByRole("button", { name: "有新內容" })).toBeVisible();
  await expect(page.getByText("新的 440")).toBeAttached();
  expect(await firstVisible(page)).toBe(seen);
  // 往前加較早的：位置不變，再有新的也不動
  await page.getByRole("button", { name: /^顯示較早的 100 項/ }).click();
  await expect(page.getByText("第 1 則：")).toBeAttached();
  await page.getByRole("button", { name: "有新內容" }).click();
  await expect(page.getByText("新的 440")).toBeInViewport();
  await expect(page.getByRole("button", { name: "有新內容" })).toHaveCount(0);
});

test("長對話：接著讀好幾頁時不每頁重畫 (只加入最後的項目)", async ({ page }) => {
  await page.addInitScript(() => {
    const w = window as unknown as { __added: number };
    w.__added = 0;
    new MutationObserver((ms) => {
      for (const m of ms) for (const n of m.addedNodes) if (n instanceof Element) w.__added += (n.matches(".ch-i") ? 1 : 0) + n.querySelectorAll(".ch-i").length;
    }).observe(document, { subtree: true, childList: true });
  });
  await open(page, 3000);
  await expect(page.locator(".ch-i")).toHaveCount(300);
  // 每頁都重畫時每頁加入 200 項，共 3000 項
  expect(await page.evaluate(() => (window as unknown as { __added: number }).__added)).toBeLessThan(1500);
});
