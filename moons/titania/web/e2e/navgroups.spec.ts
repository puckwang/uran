// 左側導覽依 Agent 分群 (docs/web/screens.md 的「左側導覽」)

import { expect, test, type Page } from "@playwright/test";

const LEAD = "00000000-0000-4000-8000-000000000001";

const reset = async ({ request }: { request: { get: (u: string) => Promise<unknown> } }) => {
  await request.get("/__e2e/approvals?reset=1");
  await request.get("/__e2e/reset");
};
test.beforeEach(reset);
test.afterEach(reset);

async function open(page: Page, hosts = "", seed = "/__e2e/coordinator") {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") errors.push(m.text());
  });
  await page.request.get(seed);
  if (hosts) await page.request.get(`/__e2e/hosts?own=1&set=${hosts}`);
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  const nav = page.getByRole("navigation", { name: "主要" });
  return { nav, group: nav.locator(".navc-sec"), done: () => expect(errors).toEqual([]) };
}

async function toggle(page: Page) {
  await page.getByRole("button", { name: "篩選對話" }).click();
  await page.getByRole("menuitemcheckbox", { name: "依 Agent 分群" }).click();
}

test("從篩選選單開關；Thread 跟著主對話，別的 Agent 做的保留頭像；重新整理後還在", async ({ page }) => {
  const { nav, group, done } = await open(page);
  await expect(group).toHaveCount(0);
  await toggle(page);
  // auto-1 只有 Thread，沒有自己開的對話，不成一群
  await expect(group.locator(".navc-sn")).toHaveText(["main", "reviewer"]);
  const main = group.nth(0);
  const thread = main.locator(".navc-nested", { hasText: "修登入 30 分鐘就逾時" });
  await expect(thread.locator(".av")).toHaveCount(1);
  const own = main.locator(".navc-nested", { hasText: "在報表頁加上匯出 CSV" });
  await expect(own.locator(".av")).toHaveCount(0);
  await expect(own.locator(".navc-st-wait")).toHaveCount(1);
  await page.reload();
  await expect(group).toHaveCount(2);
  await toggle(page);
  await expect(group).toHaveCount(0);
  await expect(nav.locator(".navc-row").first()).toHaveAttribute("href", `#/chats/${LEAD}`);
  await done();
});

test("收合：標題標出等你的與執行中的，重新整理後還收著；開著的對話在裡面時標示", async ({ page }) => {
  const { group, done } = await open(page);
  await toggle(page);
  const main = group.nth(0);
  const head = main.locator(".navc-sb");
  await main.locator(".navc-row").first().click();
  await expect(page).toHaveURL(new RegExp(`#/chats/${LEAD}$`));
  await head.focus();
  await page.keyboard.press("Enter");
  await expect(head).toHaveAttribute("aria-expanded", "false");
  await expect(main.locator(".navc-row")).toHaveCount(0);
  await expect(head).toHaveAttribute("aria-label", /^main，1 段等你，執行中/);
  await expect(head.locator(".navc-wait")).toHaveText("1 段等你");
  await expect(head).toHaveClass(/\bon\b/);
  await page.reload();
  await expect(head).toHaveAttribute("aria-expanded", "false");
  await head.click();
  await expect(main.locator(".navc-row").first()).toBeVisible();
  await done();
});

test("標題的「+」開那個 Agent 的新對話", async ({ page }) => {
  const { nav, done } = await open(page);
  await toggle(page);
  await nav.getByRole("link", { name: "新增對話：reviewer" }).click();
  await expect(page).toHaveURL(/#\/chats\/new\?agent=reviewer$/);
  await done();
});

test("其他主機的 Agent 自成一群，排在後面並標主機，「+」在那台開", async ({ page }) => {
  const { nav, group, done } = await open(page, "build-box");
  await toggle(page);
  await expect(group.locator(".navc-sn")).toHaveText(["main", "reviewer", "main", "reviewer"]);
  await expect(group.nth(0).locator(".host-tag")).toHaveCount(0);
  await expect(group.nth(2).locator(".host-tag-n")).toHaveText(["build-box", "manager"]);
  await expect(group.nth(2).locator(".navc-row").first()).toHaveAttribute("href", /#\/h\/build-box\/chats\/ffffffff-/);
  // 遠端主對話在這台電腦的 Thread：標出主機，連到這台電腦
  await expect(group.nth(2).locator(".navc-row", { hasText: "檢查 CI 設定" })).toHaveAttribute("href", "#/chats/eeeeeeee-0000-4000-8000-000000000001");
  // 只收合那一台的
  await group.nth(2).locator(".navc-sb").click();
  // 名稱仍看得到，標示不壓到「+」
  const at = await group.nth(2).evaluate((e) => {
    const box = (q: string) => e.querySelector(q)!.getBoundingClientRect();
    return { name: box(".navc-sn").width, tag: box(".navc-wait").right, plus: box(".navc-new").left };
  });
  expect(at.name).toBeGreaterThanOrEqual(30);
  expect(at.tag).toBeLessThanOrEqual(at.plus);
  await expect(group.nth(2).locator(".navc-row")).toHaveCount(0);
  await expect(group.nth(0).locator(".navc-row").first()).toBeVisible();
  await expect(nav.getByRole("link", { name: "新增對話：reviewer，在 build-box" })).toHaveAttribute("href", "#/h/build-box/chats/new?agent=reviewer");
  await done();
});

test("窄螢幕：分群的清單不超出抽屜", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 800 });
  await page.addInitScript(() => localStorage.setItem("uran.nav.grouped", "on"));
  const { nav, group, done } = await open(page);
  await page.getByRole("button", { name: "開啟導覽" }).click();
  await expect(group).toHaveCount(2);
  expect(await nav.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
  await done();
});

test("關掉分群後，捲到底仍會再載入", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 500 });
  await page.addInitScript(() => {
    if (localStorage.getItem("uran.nav.grouped") === null) localStorage.setItem("uran.nav.grouped", "on");
  });
  const { nav, group } = await open(page, "", "/__e2e/archived?open=1&n=59");
  await expect(group).toHaveCount(1);
  await toggle(page);
  const rows = nav.locator(".navc-row");
  await expect(rows).toHaveCount(40);
  await rows.last().scrollIntoViewIfNeeded();
  await nav.evaluate((e) => e.scrollTo(0, e.scrollHeight));
  await expect(rows).toHaveCount(60);
});

test("遠端對話：依時間排在清單中，標題前有手機圖示，點了看內容；分群時在它的 Agent 那群；關閉後不列", async ({ page }) => {
  const { nav, group, done } = await open(page);
  const rows = nav.locator(".navc-row");
  const remote = nav.locator('.navc-row[href*="/remote/"]');
  await expect(rows.first()).toBeVisible();
  await expect(remote).toHaveCount(0);
  await page.request.get("/__e2e/remote?state=on");
  await page.goto("/#/agents/main");
  await page.locator("main .ch-remote").click();
  await page.getByRole("menuitemcheckbox", { name: /遠端控制 main/ }).click();
  // 只列看得到內容的那段
  await expect(remote).toHaveCount(1);
  await expect(remote).toHaveAttribute("aria-label", /^修正登入頁在 Safari.*，main，遠端對話，唯讀$/);
  await expect(remote.locator(".navc-row-t > svg")).toHaveCount(1);
  await expect(remote.locator(".av-ring")).toHaveCount(0);
  await page.keyboard.press("Escape");
  await remote.click();
  await expect(page.getByText("改好了：Safari 不送出")).toBeVisible();
  await expect(remote).toHaveAttribute("aria-current", "page");
  await toggle(page);
  const own = group.filter({ has: page.locator(".navc-sn", { hasText: /^main$/ }) }).locator('.navc-row[href*="/remote/"]');
  await expect(own.locator(".navc-phone")).toHaveCount(1);
  await expect(own.locator(".navc-row-t > svg")).toHaveCount(0);
  // 收合時，開著的遠端對話在裡面也標示
  const head = group.locator(".navc-sb", { hasText: "main" }).first();
  await head.click();
  await expect(head).toHaveClass(/\bon\b/);
  await head.click();
  await group.locator(".navc-remote button").first().click();
  await page.getByRole("menuitemcheckbox", { name: /遠端控制 main/ }).click();
  await expect(remote).toHaveCount(0);
  await done();
});
