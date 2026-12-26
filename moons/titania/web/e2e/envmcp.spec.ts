// 環境頁的「MCP Server」與 Agent 頁的勾選

import { expect, test, type Page } from "@playwright/test";
import { track } from "./settle";

test.beforeEach(({ page }) => track(page));

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

async function pick(page: Page, label: string, option: string) {
  await page.getByRole("combobox", { name: label, exact: true }).click();
  await page.getByRole("option", { name: option, exact: true }).click();
}

const LONG = "https://mcp.a-very-long-host-name-for-the-narrow-screen.example.com:8443/v1/organizations/engineering-platform/mcp?project=web-frontend";

test("新增、勾選、移除 MCP Server", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await login(page);
  await page.goto("/#/environments/default?section=mcp");
  const sec = page.getByRole("region", { name: "MCP Server", exact: true });
  await expect(sec).toContainText("沒有 MCP Server");
  await sec.getByRole("button", { name: "新增 MCP Server" }).click();
  const dlg = page.getByRole("dialog", { name: "新增 MCP Server" });
  const [name, url] = [dlg.getByLabel("名稱"), dlg.getByLabel("網址")];
  await expect(name).toBeFocused();
  await expect(dlg).toContainText("所有環境共用");

  await dlg.getByRole("button", { name: "新增" }).click();
  await expect(dlg.getByRole("alert")).toHaveCount(2);
  await expect(name).toBeFocused();
  await name.fill("sentry");
  await url.fill("http://mcp.example.com/mcp");
  await dlg.getByRole("button", { name: "新增" }).click();
  await expect(url).toBeFocused();
  await expect(dlg).not.toContainText("都能連到");
  // 送出前就看得到會開放的網域
  await url.fill("https://mcp.example.com/mcp");
  await expect(dlg).toContainText("default 的所有 Agent 都能連到 mcp.example.com，包括沒勾選這個 Server 的");
  await page.screenshot({ path: "test-results/envmcp-dialog.png" });
  const sent = page.waitForRequest((r) => r.url().endsWith("/api/environments/mcp/add"));
  await dlg.getByRole("button", { name: "新增" }).click();
  expect((await sent).postDataJSON()).toEqual({ environment: "default", name: "sentry", url: "https://mcp.example.com/mcp", secret: null });
  await expect(dlg).toBeHidden();
  const row = sec.getByRole("row").filter({ hasText: "sentry" });
  await expect(row).toContainText("uran env mcp login default sentry");
  await expect(page.locator("body")).toContainText("再到 Agent 頁勾選");

  // 同名：不能蓋掉
  await sec.getByRole("button", { name: "新增 MCP Server" }).click();
  await name.fill("sentry");
  await url.fill(LONG);
  await dlg.getByRole("button", { name: "新增" }).click();
  await expect(dlg).toContainText("已有 sentry");
  await name.fill("a-server-with-a-very-long-name-1");
  await page.setViewportSize({ width: 390, height: 800 });
  expect(await dlg.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
  await page.screenshot({ path: "test-results/envmcp-dialog-narrow.png" });
  await dlg.getByRole("button", { name: "新增" }).click();
  await expect(dlg).toBeHidden();
  await sec.getByRole("button", { name: "移除 sentry" }).scrollIntoViewIfNeeded();
  expect(await sec.locator(".tablewrap").evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await page.screenshot({ path: "test-results/envmcp-narrow.png" });
  await page.setViewportSize({ width: 1280, height: 800 });
  await sec.scrollIntoViewIfNeeded();
  await page.screenshot({ path: "test-results/envmcp-wide.png" });

  // 到 Agent 頁勾選：先確認
  await row.getByRole("link", { name: "去勾選" }).click();
  const form = page.getByRole("form", { name: "Agent 設定" });
  const box = form.getByRole("group", { name: "可用的 MCP Server" }).getByRole("checkbox", { name: "sentry" });
  await expect(box).not.toBeChecked();
  await box.check();
  await page.screenshot({ path: "test-results/agentmcp-wide.png" });
  await form.getByRole("button", { name: "儲存 Agent 設定" }).click();
  const ask = page.getByRole("dialog", { name: "允許使用 MCP Server" });
  await expect(ask).toContainText("使用 MCP Server sentry");
  await page.screenshot({ path: "test-results/agentmcp-ask.png" });
  const saved = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await ask.getByRole("button", { name: "儲存" }).click();
  expect((await saved).postDataJSON()).toMatchObject({ mcp: ["sentry"] });
  await expect(form.getByText("有未儲存的變更")).toHaveCount(0);
  await page.setViewportSize({ width: 390, height: 800 });
  await box.scrollIntoViewIfNeeded();
  await page.screenshot({ path: "test-results/agentmcp-narrow.png" });
  await page.setViewportSize({ width: 1280, height: 800 });

  // 換到別的環境：勾選清掉，再選回來時還原
  await page.goto(page.url().replace("section=tools", "section=run"));
  await pick(page, "環境", "web");
  await page.goto(page.url().replace("section=run", "section=tools"));
  await expect(form).toContainText("環境 web 沒有 MCP Server");
  await page.goto(page.url().replace("section=tools", "section=run"));
  await pick(page, "環境", "default");
  await expect(form.getByText("有未儲存的變更")).toHaveCount(0);

  await page.goto("/#/environments/default?section=mcp");
  await sec.getByRole("button", { name: "移除 sentry" }).click();
  const gone = page.getByRole("dialog", { name: "移除 MCP Server" });
  await expect(gone).toContainText("下一個回合起不能用");
  await expect(gone).toContainText("撤銷");
  await gone.getByRole("button", { name: "移除" }).click();
  await expect(sec.getByRole("button", { name: "移除 sentry" })).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("用 Token 登入：選 Agent 的 Secret", async ({ page }) => {
  await login(page);
  await page.goto("/#/environments/default?section=secrets");
  const secrets = page.getByRole("region", { name: "Agent 的 Secret", exact: true });
  await secrets.getByRole("button", { name: "新增 Secret" }).click();
  const one = page.getByRole("dialog", { name: "新增 Agent 的 Secret" });
  await one.getByLabel("名稱").fill("SENTRY_TOKEN");
  await one.getByLabel("值", { exact: true }).fill("sntrys-0123456789");
  await one.getByRole("button", { name: "新增" }).click();
  await expect(one).toBeHidden();
  await page.getByRole("navigation", { name: "環境的區塊" }).getByRole("link", { name: "MCP Server" }).click();
  const sec = page.getByRole("region", { name: "MCP Server", exact: true });
  await sec.getByRole("button", { name: "新增 MCP Server" }).click();
  const dlg = page.getByRole("dialog", { name: "新增 MCP Server" });
  await dlg.getByLabel("名稱").fill("sentry");
  await dlg.getByLabel("網址").fill("https://mcp.example.com:8443/mcp");
  await pick(page, "登入", "Token：SENTRY_TOKEN");
  await expect(dlg).not.toContainText("OAuth 的登入由所有環境共用");
  await expect(dlg).toContainText("mcp.example.com:8443");
  // 送出失敗：輸入的內容還在
  await page.route("**/api/environments/mcp/add", (r) => r.fulfill({ status: 409, contentType: "application/json", body: JSON.stringify({ error: "no secret SENTRY_TOKEN in default; add it first" }) }), { times: 1 });
  await dlg.getByRole("button", { name: "新增" }).click();
  await expect(dlg).toContainText("先在「Agent 的 Secret」新增");
  await expect(dlg.getByLabel("網址")).toHaveValue("https://mcp.example.com:8443/mcp");
  await dlg.getByRole("button", { name: "新增" }).click();
  await expect(dlg).toBeHidden();
  await expect(sec.getByRole("row").filter({ hasText: "sentry" })).toContainText("SENTRY_TOKEN");
});
