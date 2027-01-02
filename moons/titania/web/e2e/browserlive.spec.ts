// 對話中的「瀏覽器 Live」：Agent 用瀏覽器時的小卡片

import { expect, test, type Page } from "@playwright/test";
import { track } from "./settle";

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

async function open(page: Page, done = false) {
  track(page);
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  const { id } = (await (await page.request.get(`/__e2e/browsing${done ? "?done=1" : ""}`)).json()) as { id: string };
  await page.goto(`/#/chats/${id}`);
}

test("小卡片有即時畫面與網址，點了在旁邊看大的", async ({ page }) => {
  await open(page);
  const card = page.getByRole("region", { name: "瀏覽器 Live" });
  await expect(card.locator("img")).toHaveAttribute("src", /^data:image\/jpeg;base64,/);
  await expect(card).toContainText("localhost:3000/orders");
  await expect(card).not.toContainText("token");
  expect((await card.boundingBox())!.width).toBeLessThanOrEqual(330);
  await card.getByRole("button", { name: "放大看瀏覽器畫面" }).click();
  const pane = page.getByRole("region", { name: "瀏覽器畫面" });
  await expect(pane.locator(".lv-bar")).toContainText("http://localhost:3000/orders");
  await expect(pane).toContainText("瀏覽器 Live");
  // 同一個畫面不顯示兩次；關閉後卡片回來
  await expect(card).toHaveCount(0);
  await pane.getByRole("button", { name: "關閉瀏覽器畫面" }).click();
  await expect(card).toBeVisible();
});

test("離開對話就不再讀取；用完收成一行，列出開過的網址", async ({ page }) => {
  let reads = 0;
  page.on("request", (r) => void (reads += r.url().includes("/api/chats/browser") ? 1 : 0));
  await open(page);
  await expect(page.getByRole("region", { name: "瀏覽器 Live" }).locator("img")).toBeVisible();
  await page.goto("/#/agents");
  await expect(page.getByRole("region", { name: "瀏覽器 Live" })).toHaveCount(0);
  const n = reads;
  await page.waitForTimeout(1200);
  expect(reads).toBe(n);

  const { id } = (await (await page.request.get("/__e2e/browsing?done=1")).json()) as { id: string };
  await page.goto(`/#/chats/${id}`);
  await page.reload();
  const done = page.locator("details.lv-done");
  await expect(done).toContainText("看了 2 頁");
  await expect(done.getByText("localhost:3000/orders/yesterday")).toBeHidden();
  await done.locator("summary").click();
  await expect(done.getByRole("listitem")).toHaveText(["localhost:3000/orders", "localhost:3000/orders/yesterday"]);
  await expect(page.getByRole("region", { name: "瀏覽器 Live" })).toHaveCount(0);
});

test("手機寬度不超出畫面", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page);
  const card = page.getByRole("region", { name: "瀏覽器 Live" });
  await expect(card.locator("img")).toBeVisible();
  const b = (await card.boundingBox())!;
  expect(b.x + b.width).toBeLessThanOrEqual(390);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
});
