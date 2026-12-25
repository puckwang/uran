// 瀏覽器畫面：打開才讀取，關閉就停

import { expect, test } from "@playwright/test";
import { track } from "./settle";

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("瀏覽器畫面：打開才讀取，可放大，關閉後不再讀取", async ({ page }) => {
  track(page);
  const reads: string[] = [];
  const picks: string[] = [];
  const polls = new Set<string | undefined>();
  page.on("request", (r) => {
    if (!r.url().includes("/api/chats/browser")) return;
    reads.push(new URL(r.url()).searchParams.get("after") ?? "");
    const tab = new URL(r.url()).searchParams.get("tab");
    if (tab) picks.push(tab);
    polls.add(r.headers()["x-uran-poll"]);
  });
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  const { id } = (await (await page.request.get("/__e2e/images")).json()) as { id: string };
  await page.goto(`/#/chats/${id}`);
  await expect(page.getByText("這是目前的登入頁。")).toBeVisible();
  expect(reads).toEqual([]);

  await page.getByRole("button", { name: "對話操作" }).click();
  await page.getByRole("menuitemcheckbox", { name: "瀏覽器畫面" }).click();
  const pane = page.getByRole("region", { name: "瀏覽器畫面" });
  await expect(pane.locator("img")).toHaveAttribute("src", /^data:image\/jpeg;base64,/);
  await expect(pane).toContainText("localhost:3000/orders");
  await expect(pane).not.toContainText("token");
  // 選分頁：只在選的那一次送
  const tabs = pane.getByRole("combobox", { name: "要看的分頁" });
  await expect(tabs).toContainText("最新：訂單 (localhost:3000/orders)");
  await tabs.click();
  await page.getByRole("option", { name: "購物車 (localhost:3000/cart)" }).click();
  await expect.poll(() => picks).toEqual(["B".repeat(32)]);
  await expect(tabs).toContainText("購物車");
  await expect(tabs).not.toContainText("最新");
  await tabs.click();
  await page.getByRole("option", { name: /^最新/ }).click();
  await expect.poll(() => picks).toEqual(["B".repeat(32), "latest"]);
  await expect(tabs).toContainText("最新");
  await expect.poll(() => reads.at(-1)).toBe("5");
  // 輪詢不算使用者的操作：放著不管時照樣閒置登出
  expect([...polls]).toEqual(["1"]);
  await pane.getByRole("button", { name: "放大瀏覽器畫面" }).click();
  await expect(page.getByRole("dialog").locator("img")).toBeVisible();
  await page.keyboard.press("Escape");

  await pane.getByRole("button", { name: "關閉瀏覽器畫面" }).click();
  await expect(pane).toHaveCount(0);
  const n = reads.length;
  await page.waitForTimeout(1200);
  expect(reads.length).toBe(n);

  // Agent 呼叫 show_browser：自己打開；關閉後同一次呼叫不再打開
  await page.request.get("/__e2e/show-browser");
  await expect(pane).toBeVisible();
  await pane.getByRole("button", { name: "關閉瀏覽器畫面" }).click();
  await expect(pane).toHaveCount(0);
  await page.waitForTimeout(4000);
  await expect(pane).toHaveCount(0);
});

test("瀏覽器畫面：預設在右邊，可換到上方並記住，與 Thread 並存", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  track(page);
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  const lead = "00000000-0000-4000-8000-000000000001";
  await page.request.get("/__e2e/coordinator");
  const { middle: first } = (await (await page.request.get("/__e2e/nested")).json()) as { middle: string };
  await page.goto(`/#/chats/${lead}`);
  const main = page.getByRole("region", { name: "對話", exact: true });
  const pane = page.getByRole("region", { name: "瀏覽器畫面" });
  const inside = main.getByRole("region", { name: "瀏覽器畫面" });
  await main.getByRole("button", { name: "對話操作" }).click();
  await page.getByRole("menuitemcheckbox", { name: "瀏覽器畫面" }).click();

  // 右邊：不在對話裡，可調整寬度；原本自動打開的 Thread 面板讓出位置
  await expect(pane.locator("img")).toBeVisible();
  await expect(inside).toHaveCount(0);
  await expect(page.getByRole("complementary", { name: "Thread" })).toHaveCount(0);
  const [m, p] = [(await main.boundingBox())!, (await pane.boundingBox())!];
  expect(p.x).toBeGreaterThanOrEqual(m.x + m.width - 1);
  expect(Math.round(p.width)).toBe(640);
  await page.getByRole("separator", { name: "右分割的寬度" }).press("ArrowLeft");
  await expect.poll(async () => Math.round((await pane.boundingBox())!.width)).toBe(656);

  // 開 Thread：移到對話上方，兩個都看得到；關掉 Thread 後回到右邊
  await page.goto(`/#/chats/${lead}?side=${first}`);
  await expect(page.getByRole("region", { name: "Thread", exact: true })).toBeVisible();
  await expect(inside).toBeVisible();
  await page.getByRole("link", { name: "關閉右分割" }).click();
  await expect(inside).toHaveCount(0);
  await expect(pane).toBeVisible();

  // 換到上方：焦點留在按鈕，重新載入後記得
  await pane.getByRole("button", { name: "移到對話上方" }).click();
  await expect(inside).toBeVisible();
  await expect(inside.getByRole("button", { name: "移到對話右邊" })).toBeFocused();
  // 上方：Thread 面板回到右邊
  await expect(page.getByRole("complementary", { name: "Thread" })).toBeVisible();
  await page.reload();
  await main.getByRole("button", { name: "對話操作" }).click();
  await page.getByRole("menuitemcheckbox", { name: "瀏覽器畫面" }).click();
  await expect(inside).toBeVisible();

  // Thread 開著時換到右邊：關閉 Thread
  await page.goto(`/#/chats/${lead}?side=${first}`);
  await inside.getByRole("button", { name: "移到對話右邊" }).click();
  await expect(page).toHaveURL(new RegExp(`#/chats/${lead}$`));
  await expect(inside).toHaveCount(0);
  await expect(pane).toBeVisible();

  // 窄螢幕：一律在上方，不能換
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(inside).toBeVisible();
  await expect(inside.getByRole("button", { name: /^移到/ })).toHaveCount(0);
  await inside.getByRole("button", { name: "關閉瀏覽器畫面" }).click();
  await expect(main.getByRole("button", { name: "對話操作" })).toBeFocused();
});
