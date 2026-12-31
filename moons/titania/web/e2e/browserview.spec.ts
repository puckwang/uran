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

  // 側欄的分頁：不在對話裡，可調整寬度
  const box = page.locator("#ch-side");
  const tab = (name: RegExp) => box.getByRole("tab", { name });
  const board = page.getByRole("complementary", { name: "Thread" });
  await expect(pane.locator("img")).toBeVisible();
  await expect(inside).toHaveCount(0);
  await expect(board).toHaveCount(0);
  await expect(tab(/^瀏覽器/)).toHaveAttribute("aria-selected", "true");
  const [m, p] = [(await main.boundingBox())!, (await box.boundingBox())!];
  expect(p.x).toBeGreaterThanOrEqual(m.x + m.width - 1);
  expect(Math.round(p.width)).toBe(640);
  await page.getByRole("separator", { name: "側欄的寬度" }).press("ArrowLeft");
  await expect.poll(async () => Math.round((await box.boundingBox())!.width)).toBe(656);

  // 開 Thread：同一塊換分頁，瀏覽器畫面留著，切回去就看得到
  await page.goto(`/#/chats/${lead}?side=${first}`);
  const thread = page.getByRole("region", { name: "Thread", exact: true });
  await expect(thread).toBeVisible();
  await expect(pane).toBeHidden();
  await tab(/^瀏覽器/).click();
  await expect(pane.locator("img")).toBeVisible();
  await expect(thread).toHaveCount(0);
  await tab(/^Thread/).click();
  await expect(thread).toBeVisible();
  await tab(/^瀏覽器/).click();

  // 換到上方：焦點留在按鈕，側欄回到 Thread；重新載入後記得
  await pane.getByRole("button", { name: "移到對話上方" }).click();
  await expect(inside).toBeVisible();
  await expect(inside.getByRole("button", { name: "移到側欄" })).toBeFocused();
  await expect(tab(/^瀏覽器/)).toHaveCount(0);
  await expect(thread).toBeVisible();
  await page.goto(`/#/chats/${lead}`);
  await page.reload();
  await main.getByRole("button", { name: "對話操作" }).click();
  await page.getByRole("menuitemcheckbox", { name: "瀏覽器畫面" }).click();
  await expect(inside).toBeVisible();
  await inside.getByRole("button", { name: "移到側欄" }).click();
  await expect(inside).toHaveCount(0);
  await expect(pane).toBeVisible();

  // 窄螢幕：一律在上方，不能換
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(inside).toBeVisible();
  await expect(inside.getByRole("button", { name: /^移到/ })).toHaveCount(0);
  await inside.getByRole("button", { name: "關閉瀏覽器畫面" }).click();
  await expect(main.getByRole("button", { name: "對話操作" })).toBeFocused();
});

test("接手瀏覽器：先提醒，滑鼠、鍵盤、貼上與中文都送出，交還後不再送", async ({ page }) => {
  track(page);
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  const { id } = (await (await page.request.get("/__e2e/images")).json()) as { id: string };
  const sent: { type: string; text?: string; key?: string; count?: number }[] = [];
  page.on("request", (r) => {
    if (r.url().endsWith("/api/chats/browser/input")) {
      const b = r.postDataJSON();
      expect([b.id, b.tab]).toEqual([id, "A".repeat(32)]);
      sent.push(...b.events);
    }
  });
  await page.goto(`/#/chats/${id}`);
  await page.getByRole("button", { name: "對話操作" }).click();
  await page.getByRole("menuitemcheckbox", { name: "瀏覽器畫面" }).click();
  const pane = page.getByRole("region", { name: "瀏覽器畫面" });
  await pane.getByRole("button", { name: "接手", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "接手瀏覽器" });
  await expect(dialog).toContainText("只用測試帳號");
  await dialog.getByRole("button", { name: "取消" }).click();
  await expect(pane.getByRole("button", { name: "放大瀏覽器畫面" })).toBeVisible();
  await pane.getByRole("button", { name: "接手", exact: true }).click();
  await dialog.getByRole("button", { name: "接手" }).click();
  await expect(pane).toContainText("你在操作，Agent 的瀏覽器暫停中");

  const input = pane.getByRole("textbox", { name: /^操作頁面/ });
  await expect(input).toBeFocused();
  await input.dblclick();
  await page.keyboard.type("a1");
  await page.keyboard.insertText("密碼");
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  await page.mouse.wheel(0, 200);
  await expect.poll(() => sent.at(-1)?.type).toBe("wheel");
  const brief = sent.filter((e) => e.type !== "move").map((e) => e.text ?? e.key ?? `${e.type}${e.count ?? ""}`);
  expect(brief).toEqual(["down1", "up1", "down2", "up2", "a", "1", "密碼", "Tab", "Enter", "wheel"]);
  // 沒有留在畫面上
  await expect(input).toHaveValue("");
  // F6 離開到「交還」
  await input.press("F6");
  await expect(pane.getByRole("button", { name: "交還" })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(input).toHaveCount(0);
  await expect(pane.getByRole("button", { name: "放大瀏覽器畫面" })).toBeVisible();
});
