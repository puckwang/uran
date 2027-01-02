// 表格依容器寬度切換版面：手機與平板 (開著導覽) 不橫向捲動，動作與主要欄位留在畫面內

import { expect, test, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

const PAGES = ["#/audit/hosts", "#/audit/packages", "#/audit/runs", "#/settings/network", "#/settings/mirror", "#/settings/cleanup", "#/settings/modes", "#/tasks?status=all", "#/system", "#/gitlab"];

for (const width of [360, 800, 1280]) {
  test(`${width}px：表格不超出容器`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    await login(page);
    for (const u of PAGES) {
      await page.goto(`/${u}`);
      const wrap = page.locator(".tablewrap, [aria-label='清理狀態'] .tw").first();
      await expect(wrap.locator("tbody tr:not(.skel-row)").first()).toBeVisible();
      await expect(wrap.locator(".skel-row")).toHaveCount(0);
      expect(await wrap.evaluate((e) => e.scrollWidth - e.clientWidth), u).toBeLessThanOrEqual(1);
    }
  });
}

for (const width of [360, 800, 1280]) {
  test(`${width}px：登入紀錄與負責的 Repository 不超出容器，路徑與刪除按鈕看得到`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    const deep = "sub-group/".repeat(6);
    const repos = [
      { agent: "reviewer", path: "gitlab/group/app/2/repo", project: "group/app", created_ms: Date.now() - 7_200_000 },
      { agent: "reviewer", path: `gitlab/group/${deep}app/23/repo`, project: `group/${deep}app`, created_ms: Date.now() - 3_600_000 },
    ];
    await page.route("**/api/stream", (r) => r.abort());
    await page.route("**/api/dashboard?range=1h", (route) => route.fulfill({ json: { repos } }));
    await login(page);
    for (const [u, name, rows] of [["#/settings/webui", "登入紀錄", 3], ["#/agents/reviewer?section=repos", "負責的 Repository", 2]] as const) {
      await page.goto(`/${u}`);
      const wrap = page.getByRole("region", { name, exact: true }).locator(".tablewrap");
      await expect(wrap.locator("tbody tr:not(.skel-row)").nth(rows - 1)).toBeVisible();
      await expect(wrap.locator(".skel-row")).toHaveCount(0);
      expect(await wrap.evaluate((e) => e.scrollWidth - e.clientWidth), name).toBeLessThanOrEqual(1);
    }
    const wrap = page.getByRole("region", { name: "負責的 Repository" }).locator(".tablewrap");
    await expect(wrap.locator("tbody tr")).toHaveCount(2);
    // 專案省略前面的群組，最後一段完整
    const last = wrap.locator(".gl-path-n").last();
    const cut = await last.evaluate((e) => {
      const r = document.createRange();
      r.selectNodeContents(e);
      return r.getBoundingClientRect().width - e.getBoundingClientRect().width;
    });
    expect(cut).toBeLessThanOrEqual(0.02);
    for (const row of await wrap.locator("tbody tr").all()) {
      expect((await row.locator("td").first().boundingBox())!.width).toBeGreaterThan(200);
      await expect(row.getByRole("button", { name: /^刪除 / })).toBeInViewport({ ratio: 1 });
    }
  });
}

test("360px：log 的訊息自己一行；分段切換不裁掉文字；總覽不被表格撐寬", async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 800 });
  await login(page);
  await page.goto("/#/audit/runs");
  expect((await page.locator(".sys-msg").first().boundingBox())!.width).toBeGreaterThan(300);
  await page.goto("/#/agents/auto-1");
  const seg = page.locator(".seg").first();
  await expect(seg).toBeVisible();
  expect(await seg.evaluate((e) => e.scrollHeight - e.clientHeight)).toBeLessThanOrEqual(0);
  await page.goto("/#/");
  await expect(page.getByRole("table", { name: "更早完成的任務" })).toBeVisible();
  expect(await page.locator(".page-body").evaluate((e) => e.scrollWidth - e.clientWidth)).toBeLessThanOrEqual(0);
});

for (const width of [360, 800, 1280]) {
  test(`${width}px：Thread 卡片的 Agent 名稱很長時，狀態一行、標題至少留一半`, async ({ page, request }) => {
    const { main } = (await (await request.get("/__e2e/coordinator")).json()) as { main: string };
    await page.setViewportSize({ width, height: 900 });
    await login(page);
    await page.goto(`/#/chats/${main}`);
    const card = page.locator(".co-tc").first();
    await expect(card).toBeVisible();
    const r = await card.evaluate((c) => {
      const title = c.querySelector(".co-tc-t")!;
      const full = title.scrollWidth;
      c.querySelector(".co-tc-m")!.textContent = `任務 #12345 · ${"a".repeat(32)} · claude-opus-model · high`;
      return { title: title.clientWidth, full, st: c.querySelector(".st")!.getBoundingClientRect().height, over: c.scrollWidth - c.clientWidth };
    });
    expect(r.title).toBeGreaterThanOrEqual(r.full * 0.5);
    expect(r.st).toBeLessThan(26);
    expect(r.over).toBeLessThanOrEqual(0);
  });
}
