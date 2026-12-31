// PostgreSQL 的一主一備 (docs/hosts.md「資料庫」)：在設定設備庫、切換、停止；兩台都寫過時在待辦選一台。

import { expect, test, type APIRequestContext, type Page } from "@playwright/test";
import { track } from "./settle";

const calls = async (request: APIRequestContext) => (await (await request.get("/__e2e/db?calls")).json()) as Record<string, unknown>[];

test.beforeEach(async ({ page, request }) => {
  await request.get("/__e2e/reset");
  track(page);
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
});
test.use({ actionTimeout: 5000 });
test.afterAll(async ({ request }) => {
  await request.get("/__e2e/reset");
});

const open = async (page: Page, request: APIRequestContext, state: string) => {
  await request.get(`/__e2e/db?state=${state}`);
  await page.goto("/#/settings/features");
  await page.getByRole("switch", { name: "資料庫" }).click();
  await page.locator(".savebar").getByRole("button", { name: "儲存" }).click();
  await expect(page.locator(".savebar-n")).toHaveText("");
  await page.goto("/#/settings/db");
  return page.getByRole("region", { name: "備庫" });
};

test("設為備庫：先寫出會換掉什麼；不能當的說明原因", async ({ page, request }) => {
  const card = await open(page, request, "hosts");
  await expect(card).toContainText("現有 8.0 MiB");
  await expect(card.getByRole("button", { name: "把 nas 設為備庫" })).toBeDisabled();
  await expect(card.getByLabel(/CPU 架構不同，不能複製/)).toBeVisible();
  await card.getByRole("button", { name: "把 vm 設為備庫" }).click();
  const ask = page.getByRole("dialog", { name: "把 vm 設為備庫" });
  await expect(ask).toContainText("vm 現在的資料會換成 manager 的");
  await expect(ask).toContainText("8.0 MiB");
  await expect(ask).toContainText("manager 的資料庫密碼會送到 vm");
  await ask.getByRole("button", { name: "取消" }).click();
  expect(await calls(request)).toEqual([]);
  await card.getByRole("button", { name: "把 vm 設為備庫" }).click();
  await ask.getByRole("button", { name: "設為備庫" }).click();
  await expect(card).toContainText("正在複製整份");
  await expect(card.getByRole("button", { name: "換成主庫" })).toHaveCount(0);
  expect(await calls(request)).toEqual([{ action: "standby", host: "vm" }]);
});

test("換主庫與停止複製；做不到時寫出原因", async ({ page, request }) => {
  const card = await open(page, request, "ok");
  await expect(card).toContainText("備庫是最新的");
  await request.get(`/__e2e/db?state=ok&fail=${encodeURIComponent("the standby is not copying right now, so the primary cannot be switched without losing data")}`);
  await card.getByRole("button", { name: "換成主庫" }).click();
  await page.getByRole("dialog", { name: "換主庫" }).getByRole("button", { name: "換主庫" }).click();
  await expect(page.getByText("備庫沒有接上主庫，現在切換會遺失資料").first()).toBeVisible();
  await request.get("/__e2e/db?state=ok");
  await card.getByRole("button", { name: "停止複製" }).click();
  await page.getByRole("dialog", { name: "停止複製" }).getByRole("button", { name: "停止複製" }).click();
  await expect(card).toHaveCount(0);
  expect(await calls(request)).toEqual([
    { action: "switch_there", host: "vm" },
    { action: "stop", host: "vm" },
  ]);
});

test("連不上時：主庫那台只說明，備庫那台可以升為主庫", async ({ page, request }) => {
  const card = await open(page, request, "offline");
  await expect(card).toContainText("vm 沒有連上，連上後自動補齊");
  await expect(card.getByRole("button", { name: "升為主庫" })).toHaveCount(0);
  await request.get("/__e2e/db?state=standby");
  await page.reload();
  await expect(card).toContainText("連不上 mac，manager 的 Agent 只能讀");
  await card.getByRole("button", { name: "升為主庫" }).click();
  const ask = page.getByRole("dialog", { name: "升為主庫" });
  await expect(ask).toContainText("mac 還沒送過來的不在裡面");
  await ask.getByRole("button", { name: "升為主庫" }).click();
  await expect(card).toContainText("切換中");
  expect(await calls(request)).toEqual([{ action: "promote", host: "mac" }]);
});

test("兩台都寫過：待辦列出兩台的最後寫入，選一台", async ({ page, request }) => {
  await request.get("/__e2e/db?state=choose");
  await page.goto("/#/approvals");
  const card = page.getByRole("region", { name: "選一台的資料庫" });
  await expect(card).toContainText("45.0 MiB，最後寫入 3 分前");
  await expect(card).toContainText("50.0 MiB，最後寫入 2 小時前");
  await card.getByRole("button", { name: "留下 vm 的" }).click();
  const ask = page.getByRole("dialog", { name: "留下 vm 的資料" });
  await expect(ask).toContainText("manager 的資料會換成 vm 的");
  await expect(ask).toContainText("45.0 MiB");
  await ask.getByRole("button", { name: "留下 vm 的" }).click();
  await expect(card).toHaveCount(0);
  expect(await calls(request)).toEqual([{ action: "keep_there", host: "vm" }]);
});
