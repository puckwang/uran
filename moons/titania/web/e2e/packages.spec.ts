// 套件名稱連到官方網站的套件頁：核准頁、對話、總覽、學到的套件、套件白名單與稽核。

import { expect, test, type Locator, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

async function opens(link: Locator, url: string) {
  await expect(link).toHaveAttribute("href", url);
  await expect(link).toHaveAttribute("target", "_blank");
  await expect(link).toHaveAttribute("rel", "noopener noreferrer");
}

test("套件名稱點了在新分頁開啟官方頁面", async ({ page }) => {
  await page.request.get("/__e2e/approvals?reset=1&many=1");
  await login(page);
  const pkg = "https://www.npmjs.com/package/pkg-0";

  // 總覽：點名稱不離開總覽
  await page.context().route("https://www.npmjs.com/**", (r) => r.fulfill({ body: "npm" }));
  const row = page.locator("li.ov-row").filter({ hasText: "pkg-0" });
  await opens(row.getByRole("link", { name: "pkg-0" }), pkg);
  const before = page.url();
  const popup = page.waitForEvent("popup");
  await row.getByRole("link", { name: "pkg-0" }).click();
  expect((await popup).url()).toBe(pkg);
  expect(page.url()).toBe(before);

  await page.goto("/#/approvals");
  await opens(page.locator("article.ap-card h2").getByRole("link", { name: "pkg-0" }), pkg);

  await page.goto("/#/settings/packages");
  await opens(page.getByRole("link", { name: "left-pad", exact: true }), "https://www.npmjs.com/package/left-pad");
  await opens(page.getByRole("link", { name: "requests", exact: true }), "https://pypi.org/project/requests/");
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "檢視學到的套件" }).click();
  const review = page.getByRole("group", { name: "學到的套件" });
  await opens(review.getByRole("link", { name: "Newtonsoft.Json" }), "https://www.nuget.org/packages/Newtonsoft.Json");
  // 疑似仿冒的：兩個名稱都能點開比對
  const risky = review.locator("tbody tr").filter({ hasText: "lodahs" });
  await opens(risky.getByRole("link", { name: "lodahs" }), "https://www.npmjs.com/package/lodahs");
  await opens(risky.getByRole("link", { name: "lodash" }), "https://www.npmjs.com/package/lodash");

  await page.goto("/#/audit/packages");
  await opens(page.getByRole("link", { name: "left-pad-4", exact: true }), "https://www.npmjs.com/package/left-pad-4");
  await page.request.get("/__e2e/approvals?reset=1");
});

test("審查時看得到套件檢查的結果與套件資料", async ({ page }) => {
  await page.request.get("/__e2e/approvals?packages=1");
  await login(page);
  await page.goto("/#/approvals");
  const push = page.locator("article.ap-card").filter({ hasText: "Push 到 group/app" });
  await expect(push.getByText("有已知的惡意套件")).toBeVisible();
  await expect(push.getByText(/npm axios@1\.14\.1：惡意套件 MAL-2026-1/)).toBeVisible();
  const card = page.locator("article.ap-card").filter({ hasText: "left-pad" });
  await expect(card.getByText(/^AGPL-3\.0-only 授權：/)).toBeVisible();
  await opens(card.getByRole("group", { name: "套件資料" }).getByRole("link", { name: "example/repo" }), "https://github.com/example/repo");

  await page.goto("/#/settings/packages");
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "檢視學到的套件" }).click();
  await page.getByRole("button", { name: "查看 Newtonsoft.Json 的資料" }).click();
  await expect(page.getByRole("group", { name: "套件資料" }).getByText("共 1,234,567 次")).toBeVisible();
  await page.request.get("/__e2e/approvals?reset=1");
});
