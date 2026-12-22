// 對話中的圖片：預設按了才讀，可改為自動顯示；不能顯示的說明原因

import { expect, test, type Page } from "@playwright/test";
import { track } from "./settle";

async function open(page: Page) {
  track(page);
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  const { id } = (await (await page.request.get("/__e2e/images")).json()) as { id: string };
  await page.goto(`/#/chats/${id}`);
  await expect(page.getByText("這是目前的登入頁。")).toBeVisible();
}

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("圖片：隱藏 tool 呼叫時仍看得到；按了才讀取，可放大", async ({ page }) => {
  const reads: string[] = [];
  page.on("request", (r) => r.url().includes("/api/chats/image") && reads.push(new URL(r.url()).search));
  const csp: string[] = [];
  page.on("console", (m) => m.text().includes("Content Security Policy") && csp.push(m.text()));
  await open(page);
  const box = page.getByRole("region", { name: "Agent 提供的圖片" });
  await expect(box).toHaveCount(1);
  await expect(box.locator("img")).toHaveCount(0);
  await expect(box).toContainText("圖片超過 4 MiB，沒有保存");
  expect(reads).toEqual([]);
  await box.getByRole("button", { name: "顯示圖片 1，320×180" }).click();
  const img = box.locator("img");
  await expect(img).toHaveAttribute("src", /^data:image\/png;base64,/);
  await expect.poll(() => img.evaluate((i: HTMLImageElement) => [i.naturalWidth, i.naturalHeight])).toEqual([320, 180]);
  expect(reads.map((r) => new URLSearchParams(r).get("part"))).toEqual(["0", "1"]);
  await box.getByRole("button", { name: "顯示圖片 2，320×180" }).click();
  await expect(box).toContainText("圖片已清除");
  await box.getByRole("button", { name: "放大圖片 1，320×180" }).click();
  await expect(page.getByRole("dialog").locator("img")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(csp).toEqual([]);
});

test("圖片：「⋯」選單改為自動顯示，重新整理後保留", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "對話操作" }).last().click();
  await page.getByRole("menuitemcheckbox", { name: "自動顯示圖片" }).click();
  const img = page.getByRole("region", { name: "Agent 提供的圖片" }).locator("img");
  await expect(img).toHaveCount(1);
  await page.reload();
  await expect(img).toHaveCount(1);
  // 長寬比不變
  const b = (await img.boundingBox())!;
  expect(Math.abs(b.width / b.height - 16 / 9)).toBeLessThan(0.05);
});
