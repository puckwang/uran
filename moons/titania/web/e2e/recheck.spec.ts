// 讀取失敗、批次操作中途失敗與篩選：不把「讀不到」顯示成「沒有」

import { expect, test, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

/** 即時更新會推送 mock server 的資料：回應由測試提供時不連串流 */
const noStream = (page: Page) => page.route("**/api/stream*", (r) => r.fulfill({ status: 200, contentType: "text/event-stream", body: "" }));

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("任務：流程列各自連到對應的狀態篩選", async ({ page }) => {
  await login(page);
  await page.goto("/#/tasks");
  const rows = page.locator("main table.grid tbody tr");
  await expect(rows.first()).toBeVisible();
  const flow = page.getByRole("list", { name: "流程" });
  await flow.getByRole("link", { name: /個等你回答/ }).click();
  await expect(rows).toHaveCount(1);
  await expect(rows).toContainText("等待回答");
  await flow.getByRole("link", { name: /^今天失敗/ }).click();
  await expect(page.getByRole("combobox", { name: "狀態" })).toContainText("失敗");
  await expect(rows.first()).toContainText("失敗的任務");
  for (const s of await rows.locator(".tk-st").allTextContents()) expect(s).toContain("失敗");
  await page.reload();
  await expect(rows.first()).toContainText("失敗的任務");
});

for (const [name, path, hash, field] of [
  ["Agent 設定", "**/api/settings/config", "/#/settings/agent", ".frow"],
  ["Secret", "**/api/settings/secrets", "/#/settings/secrets", "input[type=password]"],
  ["版本", "**/api/settings/version", "/#/settings/version", ".frow"],
] as const)
  test(`設定：${name}讀取失敗時不顯示空的表單，可重試`, async ({ page }) => {
    await login(page);
    let fail = true;
    await page.route(path, (r) => (fail ? r.fulfill({ status: 503, json: { error: "uran core is not connected" } }) : r.fallback()));
    await page.goto(hash);
    const retry = page.locator(".form").getByRole("button", { name: "重試" });
    await expect(retry).toBeVisible();
    await expect(page.locator(`.form ${field}:visible`)).toHaveCount(0);
    await expect(page.getByText("未設定")).toHaveCount(0);
    fail = false;
    await retry.click();
    await expect(page.locator(`.form ${field}`).first()).toBeVisible();
    await expect(retry).toHaveCount(0);
  });

test("設定：版本載入中的骨架與資料列同樣的內距與高度", async ({ page }) => {
  await login(page);
  let release = () => {};
  const held = new Promise<void>((r) => (release = r));
  await page.route("**/api/settings/version", async (r) => {
    await held;
    await r.fallback();
  });
  await page.goto("/#/settings/version");
  const box = (sel: string) =>
    page.locator(sel).evaluateAll((els) =>
      els.map((e) => {
        const s = getComputedStyle(e);
        return [s.paddingLeft, s.paddingRight, e.getBoundingClientRect().height];
      }),
    );
  await expect(page.locator(".frow-skel")).toHaveCount(4);
  const skel = await box(".frow-skel");
  release();
  await expect(page.locator(".fcard > .frow")).toHaveCount(4);
  expect(skel).toEqual(await box(".fcard > .frow"));
});

test("網域：必要的不能勾選；批次移除中途失敗時說明已移除幾個、哪個失敗", async ({ page }) => {
  await login(page);
  await page.route("**/api/settings/network", (r) =>
    r.request().method() === "GET" ? r.fulfill({ json: ["a.example.com", "api.anthropic.com", "b.example.com", "c.example.com"].map((domain) => ({ domain, include_subdomains: false })) }) : r.fallback(),
  );
  const sent: string[] = [];
  await page.route("**/api/settings/network/remove", (r) => {
    const { domain } = r.request().postDataJSON() as { domain: string };
    sent.push(domain);
    return domain === "b.example.com" ? r.fulfill({ status: 400, json: { error: "b.example.com is not in the allowlist" } }) : r.fulfill({ json: {} });
  });
  await page.goto("/#/settings/network");
  await page.getByLabel("全選").check();
  await expect(page.getByLabel("全選")).toBeChecked();
  await expect(page.getByLabel("選取 api.anthropic.com")).toBeDisabled();
  await expect(page.getByLabel("選取 api.anthropic.com")).not.toBeChecked();
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "移除" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "移除", exact: true }).click();
  await expect(page.locator("#toasts").getByRole("alert")).toContainText("已移除 1 個網域；b.example.com 失敗");
  await expect(page.locator("#toasts").getByRole("alert")).toContainText("其餘 1 個未送出");
  expect(sent).toEqual(["a.example.com", "b.example.com"]);
});

test("核准：已處理的顯示摘要第一行，可展開全文", async ({ page }) => {
  await noStream(page);
  await login(page);
  const at = new Date().toISOString();
  await page.route(/\/api\/approvals(\?|$)/, (r) => r.fulfill({ json: [{ id: 91, action: "push", summary: "allow registry.example.com\n第二行的細節", status: "approved", agent: "main", task_id: null, created: at, expires: at }] }));
  await page.goto("/#/approvals?status=done");
  const line = page.locator(".ap-line");
  await expect(line).toContainText("allow registry.example.com");
  await expect(line).not.toContainText("第二行的細節");
  await line.getByRole("button").click();
  await expect(line.locator("pre")).toContainText("第二行的細節");
  await line.getByRole("button").click();
  await expect(line.locator("pre")).toHaveCount(0);
});

test("用量分析：勾選的 session 不在新的期間時當成沒有勾選", async ({ page }) => {
  await noStream(page);
  await login(page);
  const first = page.waitForResponse(/\/api\/usage\?range=/);
  await page.goto("/#/usage");
  const d = (await (await first).json()) as { sessions: { session: string }[] };
  const table = page.locator("table", { hasText: "Session" }).first();
  await table.locator("tbody input[type=checkbox]").first().check();
  await expect(page.locator(".us-chips")).toBeVisible();
  await page.route(/\/api\/usage\?range=/, (r) => r.fulfill({ json: { ...d, sessions: d.sessions.map((s) => ({ ...s, session: `other-${s.session}` })) } }));
  await page.getByRole("group", { name: "期間" }).getByRole("button").last().click();
  await expect(page.locator(".us-chips")).toHaveCount(0);
  await expect(page.locator(".us-v").first()).not.toHaveText(/^0/);
});

test("稽核：由任務連過來時預設最長的期間", async ({ page }) => {
  await login(page);
  const req = page.waitForRequest((r) => /\/api\/audit\?.*days=90.*q=task%3D7/.test(r.url()));
  await page.goto("/#/audit/tasks?q=task%3D7");
  await req;
  await expect(page.getByRole("combobox", { name: "時間" })).toContainText("90 天");
});
