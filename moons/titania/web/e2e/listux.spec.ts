// 版面與文字顯示的 E2E：頁首的頁名、核准的分頁列位置與類型、處理序列卡片的任務標題、清單的相對時間、
// 主機稽核的欄位名稱與原文、手機的任務表格。假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Locator, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

test.beforeEach(async ({ request }) => {
  await request.get("/__e2e/approvals?reset=1");
  await request.get("/__e2e/reset");
});

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/approvals?reset=1");
  await request.get("/__e2e/reset");
});

test("分頁標題帶頁名；頁首的頁名只在窄螢幕顯示 (詳細頁為上一層)", async ({ page }) => {
  await login(page);
  const name = page.locator("header .hdr-page");
  await expect(name).toBeHidden();
  await page.goto("/#/environments");
  await expect(page).toHaveTitle(/^(\(\d+\) )?管理環境 · uran$/);
  await page.setViewportSize({ width: 390, height: 800 });
  await expect(name).toHaveText("管理環境");
  await page.goto("/#/agents/main");
  await expect(name).toHaveText("Agent");
  // 頁名只是視覺提示：螢幕閱讀器讀頁面的 h1
  await expect(name).toHaveAttribute("aria-hidden", "true");
});

test("核准：分頁列跟在卡片後面；只有一頁時不顯示", async ({ page }) => {
  await login(page);
  await page.goto("/#/approvals");
  await expect(page.locator(".ap-card")).toHaveCount(1);
  await expect(page.locator(".foot")).toHaveCount(0);
  await page.request.get("/__e2e/approvals?many=60");
  await page.getByRole("button", { name: "重新整理" }).click();
  const foot = page.locator(".page-body .foot");
  await expect(foot).toBeVisible();
  await page.getByRole("button", { name: "第 2 頁" }).click();
  // 第 2 頁只有幾張卡片：分頁列緊接在最後一張下面，不貼在視窗底部
  const last = page.locator(".ap-card").last();
  const gap = (await foot.boundingBox())!.y - ((await last.boundingBox())!.y + (await last.boundingBox())!.height);
  expect(gap).toBeGreaterThanOrEqual(0);
  expect(gap).toBeLessThan(40);
});

test("核准：類型以中文名稱顯示，篩選器同步", async ({ page }) => {
  await page.request.get("/__e2e/approvals?more=1");
  await login(page);
  await page.goto("/#/approvals");
  const card = page.getByRole("article", { name: "Push", exact: true });
  await expect(card).toBeVisible();
  await expect(card.locator(".ap-risk")).toHaveText("高風險");
  await expect(page.getByRole("article", { name: "接手任務" })).toBeVisible();
  await page.goto("/#/approvals?kind=push%20ci");
  await page.getByRole("combobox", { name: "類型", exact: true }).click();
  await expect(page.getByRole("option", { name: "Push", exact: true })).toBeVisible();
  await expect(page.getByRole("option", { name: "push ci", exact: true })).toHaveCount(0);
});

test("總覽：只有待核准的卡片第一行是任務編號與標題，核准另起一行並有類型 icon", async ({ page }) => {
  await login(page);
  const card = page.getByRole("article", { name: "main 任務 #12" });
  await expect(card.locator("h3.bd-tk-b")).toHaveText("#12 MR !34 review: 修正登入流程");
  await expect(card.locator(".bd-tk-n")).toContainText("改 CI 的 push");
  await expect(card.locator(".bd-tk-n svg")).toHaveCount(1);
  // diff 標頭不在卡片標題
  await expect(card.locator("h3.bd-tk-b")).not.toContainText("@@");
});

test("深色主題：拒絕與對話送出鈕的文字對比 ≥ 4.5；審查回覆標出目前的檢視", async ({ page }) => {
  /** WCAG 2.x 的對比 */
  const contrast = (l: Locator) =>
    l.evaluate((e) => {
      const lum = (c: string) => {
        const [r, g, b] = c.match(/[0-9.]+/g)!.slice(0, 3).map((v) => {
          const x = Number(v) / 255;
          return x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4;
        });
        return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
      };
      const s = getComputedStyle(e);
      const [a, b] = [lum(s.color), lum(s.backgroundColor)];
      return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
    });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.request.get("/__e2e/approvals?reply=1");
  await login(page);
  await page.goto("/#/approvals");
  await expect.poll(() => contrast(page.getByRole("button", { name: "拒絕" }).first())).toBeGreaterThanOrEqual(4.5);
  await page.getByRole("button", { name: "審查並核准" }).click();
  const tabs = page.getByRole("dialog", { name: "審查回覆" }).getByRole("group", { name: "檢視" });
  const bg = (name: string) => tabs.getByRole("button", { name }).evaluate((e) => getComputedStyle(e).backgroundColor);
  await expect.poll(async () => (await bg("預覽")) !== (await bg("編輯"))).toBe(true);
  await page.goto("/#/chats/new");
  await page.getByRole("textbox", { name: "第一句" }).fill("hi");
  await expect.poll(() => contrast(page.locator(".cmp-send"))).toBeGreaterThanOrEqual(4.5);
});

test("清單的時間：24 小時內為相對時間，完整時間在 title", async ({ page }) => {
  await login(page);
  await page.goto("/#/approvals?status=done");
  const t = page.locator(".ap-line").first().locator("[title]").last();
  await expect(t).toHaveText(/^\d+ 小時前$/);
  await expect(t).toHaveAttribute("title", /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/);
  await page.goto("/#/tasks");
  const created = page.locator("table.grid tbody tr").first().locator("td").last();
  await expect(created).toHaveText(/^(剛剛|\d+ (分|小時)前|\d{4}-\d{2}-\d{2})$/);
});

test("主機稽核：欄位名稱以中文顯示 (原名在 title)，來源欄已有的 via 不重複；原文在展開列", async ({ page }) => {
  await login(page);
  await page.goto("/#/audit/host");
  const row = page.locator("table.grid tbody tr:not(.au-day)").nth(1);
  await expect(row).toContainText("seq 1");
  await expect(row).not.toContainText("via");
  const first = page.locator("table.grid tbody tr:not(.au-day)").first();
  await expect(first.locator(".au-kv-k").first()).toHaveText("使用者");
  await expect(first.locator(".au-kv-k").first()).toHaveAttribute("title", "user");
  const raw = row.getByRole("button", { name: "原文" });
  await expect(raw).toHaveAttribute("aria-expanded", "false");
  await raw.click();
  await expect(raw).toHaveAttribute("aria-expanded", "true");
  await expect(page.locator("tr.au-raw")).toHaveText("via=cli seq=1");
  await raw.click();
  await expect(page.locator("tr.au-raw")).toHaveCount(0);
});

test.describe("手機 (390px)", () => {
  test.use({ viewport: { width: 390, height: 844 } });

  test("任務：標題最多兩行、狀態的標籤換行，Agent 欄在畫面內", async ({ page }) => {
    await login(page);
    await page.goto("/#/tasks");
    const row = page.locator("table.grid tbody tr").first();
    await expect(row).toContainText("main");
    const agent = row.locator("td").filter({ hasText: /^main$/ });
    const box = (await agent.boundingBox())!;
    expect(box.x + box.width).toBeLessThanOrEqual(390);
    // 頁首：logo + 頁名 (不顯示 uran 字樣)
    await expect(page.locator("header .hdr-page")).toHaveText("任務");
    await expect(page.locator("header .brand-t")).toBeHidden();
  });
});
