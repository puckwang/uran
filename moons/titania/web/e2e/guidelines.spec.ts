// 設計規範 (docs/web/design.md) 的 E2E：面板不超出畫面、降低防護的後果、核准按鈕的顏色、選單與頁名、可用的內建 tool。

import { expect, test, type Locator, type Page } from "@playwright/test";
import { openSettingsLink } from "./settle";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

// 假資料回到初始值：前面的 spec 留下的核准會改變第一張卡片
test.beforeEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

const background = (l: Locator) => l.evaluate((e) => getComputedStyle(e).backgroundColor);

test("鈴鐺的面板在手機寬度不超出畫面，在頂列下方", async ({ page }) => {
  await login(page);
  for (const width of [340, 360, 390, 430, 600, 720, 721, 1280]) {
    await page.setViewportSize({ width, height: 800 });
    await page.getByRole("banner").getByRole("button", { name: /^待處理/ }).click();
    const panel = page.getByRole("region", { name: "待處理" });
    const box = (await panel.boundingBox())!;
    expect(box.x, `${width}px 的左邊`).toBeGreaterThanOrEqual(8);
    expect(box.x + box.width, `${width}px 的右邊`).toBeLessThanOrEqual(width - 8);
    const bar = (await page.getByRole("banner").boundingBox())!;
    // 寬螢幕的按鈕比頂列矮，面板貼著按鈕
    expect(box.y).toBeGreaterThanOrEqual(bar.y + bar.height - 4);
    await page.keyboard.press("Escape");
    await expect(panel).toHaveCount(0);
  }
});

test("會降低防護的設定：選了才顯示後果，改回來就消失", async ({ page }) => {
  await login(page);
  await page.goto("/#/settings/permissions");
  const row = page.getByRole("region", { name: "GitLab 的例外" }).locator(".frow").filter({ has: page.getByText("Force push", { exact: true }) });
  const pick = async (value: string) => {
    await row.getByRole("combobox").click();
    await page.getByRole("option", { name: value, exact: true }).click();
  };
  await expect(row.getByRole("combobox")).toContainText("詢問");
  await expect(row.locator(".frow-w")).toHaveCount(0);
  await pick("允許");
  await expect(row.locator(".frow-w")).toHaveText("遠端的 commit 可能遺失");
  await pick("詢問");
  await expect(row.locator(".frow-w")).toHaveCount(0);
});

test("核准與拒絕：核准頁與看全文的顏色相同，都不是紅綠底", async ({ page }) => {
  await login(page);
  await page.goto("/#/approvals");
  const card = page.locator(".ap-card").filter({ has: page.getByRole("button", { name: "看全文後核准" }) }).first();
  const allow = await background(card.locator(".btn.allow"));
  const deny = await background(card.getByRole("button", { name: "拒絕" }));
  // 假資料的這一筆是高風險：紅框的數量固定，後面的檢查才會等到畫面讀完
  const high = 1;
  await expect(card.locator(".btn.allow.high")).toHaveCount(high);
  await card.getByRole("button", { name: "看全文後核准" }).click();
  const dlg = page.getByRole("dialog", { name: "看全文後核准" });
  await expect(dlg.getByRole("button", { name: "核准", exact: true })).toBeEnabled();
  expect(await background(dlg.locator(".btn.allow"))).toBe(allow);
  expect(await background(dlg.getByRole("button", { name: "拒絕" }))).toBe(deny);
  await expect(dlg.locator(".btn.allow.high")).toHaveCount(high);
  await expect(dlg.locator(".btn.ok, .btn.danger")).toHaveCount(0);
  await dlg.getByRole("button", { name: "關閉" }).click();
  // 總覽的兩個入口：處理序列的卡片、任務的等待清單
  await page.goto("/#/");
  await expect(page.locator(".bd-tk .btn.allow.high")).toHaveCount(high);
  await expect(page.locator(".apb.allow.high")).toHaveCount(high);
  await expect(page.locator(".bd-tk .btn.ok, .bd-tk .btn.danger, .apb.ok, .apb.no")).toHaveCount(0);
});

test("核准的按鈕：滑鼠移上時文字仍看得清楚，高風險維持紅框", async ({ page }) => {
  await login(page);
  for (const theme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: theme });
    await page.goto("/#/approvals");
    const button = page.locator(".ap-card .btn.allow").first();
    await expect(button).toBeEnabled();
    // 高風險與一般各量一次 (假資料只有高風險，一般的由 class 切換)
    for (const high of [true, false]) {
      await button.evaluate((e, on) => e.classList.toggle("high", on), high);
      await page.mouse.move(0, 0);
      await page.waitForTimeout(300);
      const border = await button.evaluate((e) => getComputedStyle(e).borderTopColor);
      await button.hover();
      await page.waitForTimeout(300);
      const seen = await button.evaluate((e) => {
        const ctx = document.createElement("canvas").getContext("2d", { willReadFrequently: true })!;
        const lum = (c: string) => {
          ctx.fillStyle = c;
          ctx.fillRect(0, 0, 1, 1);
          const [r, g, b] = [...ctx.getImageData(0, 0, 1, 1).data].map((v) => (v / 255 <= 0.03928 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4));
          return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
        };
        const s = getComputedStyle(e);
        const [x, y] = [lum(s.backgroundColor), lum(s.color)].sort((m, n) => n - m);
        return { contrast: (x! + 0.05) / (y! + 0.05), border: s.borderTopColor };
      });
      expect(seen.contrast, `${theme} ${high ? "高風險" : "一般"}`).toBeGreaterThanOrEqual(4.5);
      expect(seen.border).toBe(border);
    }
  }
});

test("選單的文字與頁名相同；可用的內建 tool 勾選代表可以用", async ({ page }) => {
  await login(page);
  for (const name of ["管理 Agent", "管理環境"] as const) {
    await openSettingsLink(page, name);
    await expect(page.locator("main h1")).toHaveText(name);
  }
  await page.goto("/#/agents/main?section=tools");
  const tools = page.getByRole("group", { name: "可用的內建 tool" });
  const search = tools.getByRole("checkbox", { name: "WebSearch" });
  await expect(search).toBeChecked();
  await search.uncheck();
  const save = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await page.getByRole("button", { name: "儲存 Agent 設定" }).click();
  expect((await save).postDataJSON()).toMatchObject({ disabled_tools: ["WebSearch"] });
  await expect(search).not.toBeChecked();
  await expect(tools.getByRole("checkbox", { name: "WebFetch" })).toBeChecked();
});
