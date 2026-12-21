// 版面與回饋的 E2E：稽核分頁與摘要連結、核准的網址篩選與依任務分組、區段導覽、排序、離開設定前確認、即時檢查。
// 假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Page } from "@playwright/test";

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

test("稽核：分頁在上方、摘要的數字可點到對應分頁", async ({ page }) => {
  await login(page);
  await page.goto("/#/audit");
  const tabs = page.locator(".side-tabs nav.subtabs");
  await expect(tabs).toBeVisible();
  await page.getByRole("region", { name: "對外連線" }).getByRole("link", { name: "對外連線" }).click();
  await expect(page).toHaveURL(/#\/audit\/hosts$/);
  await page.goto("/#/audit");
  await page.getByRole("region", { name: "套件請求" }).getByRole("link").click();
  await expect(page).toHaveURL(/#\/audit\/packages$/);
  // 無法解析沒有對應分頁：不是連結
  await page.goto("/#/audit");
  await expect(page.getByRole("region", { name: "無法解析" }).getByRole("link")).toHaveCount(0);
});

test("核准：篩選寫入網址、重新整理後保留；不合格的網址回到預設；待核准依任務分組", async ({ page }) => {
  await page.request.get("/__e2e/approvals?reset=1&add=1");
  await login(page);
  await page.goto("/#/approvals");
  await expect(page.locator(".ap-group").first()).toBeVisible();
  await expect(page.locator(".ap-group-h").first()).toContainText("任務 #");
  await page.getByRole("combobox", { name: "狀態", exact: true }).click();
  await page.getByRole("option", { name: "已處理", exact: true }).click();
  await expect(page).toHaveURL(/#\/approvals\?status=done$/);
  await page.reload();
  await expect(page.getByRole("combobox", { name: "狀態", exact: true })).toContainText("已處理");
  // 重複的鍵：整個忽略
  await page.goto("/#/approvals?status=done&status=pending");
  await expect(page.getByRole("combobox", { name: "狀態", exact: true })).toContainText("待核准");
});

test("Agent 詳細：左側選單切換區塊 (網址帶區塊；上一頁回到上一個區塊；沒有頁內的區段導覽)", async ({ page }) => {
  await login(page);
  await page.goto("/#/agents/main");
  await expect(page.getByRole("navigation", { name: "區段" })).toHaveCount(0);
  const nav = page.getByRole("navigation", { name: "Agent 的區塊" });
  await expect(nav).toBeVisible();
  await nav.getByRole("link", { name: "Context" }).click();
  await expect(page).toHaveURL(/#\/agents\/main\?section=context$/);
  await expect(page.getByRole("region", { name: "Context" })).toBeVisible();
  await expect(page.getByRole("region", { name: "模式" })).toBeHidden();
  await nav.getByRole("link", { name: "對話" }).click();
  await expect(page.getByRole("region", { name: "對話" })).toBeVisible();
  await page.goBack();
  await expect(page.getByRole("region", { name: "Context" })).toBeVisible();
});

test("網路白名單：欄位標題可排序", async ({ page }) => {
  await login(page);
  await page.goto("/#/settings/network");
  const th = page.getByRole("columnheader", { name: "網域" });
  const cells = page.locator("tbody tr td:first-child");
  await expect(cells.first()).toBeVisible();
  await th.getByRole("button").click();
  await expect(th).toHaveAttribute("aria-sort", "ascending");
  const asc = await cells.allTextContents();
  expect(asc).toEqual([...asc].sort((a, b) => a.localeCompare(b, undefined, { numeric: true })));
  await th.getByRole("button").click();
  await expect(th).toHaveAttribute("aria-sort", "descending");
  expect(await cells.allTextContents()).toEqual([...asc].reverse());
});

test("設定：有未儲存的變更時，切換分頁要確認；取消留在原頁", async ({ page }) => {
  await login(page);
  await page.goto("/#/settings/agent");
  const memory = page.getByLabel("記憶體", { exact: true });
  // 其他測試可能改過設定 (假伺服器不重設)：換成不同的值
  await expect(memory).toHaveValue(/^\d+g$/);
  const next = (await memory.inputValue()) === "16g" ? "20g" : "16g";
  await memory.fill(next);
  await expect(page.locator(".savebar-n")).toHaveText("1 項變更");
  const sub = page.getByRole("navigation", { name: "設定" });
  await sub.getByRole("link", { name: "一般" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("放棄 1 項未儲存的變更？");
  await dialog.getByRole("button", { name: "取消" }).click();
  await expect(page).toHaveURL(/#\/settings\/agent$/);
  await expect(memory).toHaveValue(next);
  await sub.getByRole("link", { name: "一般" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "放棄變更" }).click();
  await expect(page).toHaveURL(/#\/settings\/general$/);
});

test("新增 Agent：名稱即時檢查", async ({ page }) => {
  await login(page);
  await page.goto("/#/agents");
  await page.getByRole("button", { name: "新增 Agent" }).click();
  const dialog = page.getByRole("dialog");
  const name = dialog.getByLabel("名稱", { exact: true });
  await name.fill("Bad Name");
  await expect(dialog.getByRole("alert")).toBeVisible();
  await name.fill("good-name");
  await expect(dialog.getByRole("alert")).toHaveCount(0);
});
