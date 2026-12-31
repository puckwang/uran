// 用量分析頁的 E2E：期間、勾選 session 只看那些、開 session 詳細 (時間軸與診斷)。版面與捲動。

import { expect, test, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

async function choose(page: Page, name: string, option: string) {
  await page.getByRole("combobox", { name, exact: true }).click();
  await page.getByRole("option", { name: option, exact: true }).click();
}

/** 假伺服器的 fps 的 session (e2e/usage.mjs) */
const SID = "2926dd8c-1234-4abc-9def-0123456789ab";

test("用量分析：總覽、只看選取的 session、session 詳細", async ({ page }) => {
  await login(page);
  await page.goto("/#/usage");
  await expect(page.getByRole("heading", { name: "用量分析" })).toBeVisible();
  await expect(page.locator(".us-tile").filter({ hasText: "Cache hit" })).toContainText("96.");
  await page.screenshot({ path: "test-results/usage-overview.png", fullPage: true });
  await page.getByRole("checkbox", { name: `只看 ${SID}` }).check();
  await expect(page.locator(".us-tile").filter({ hasText: "Sessions" })).toContainText("1");
  await page.getByRole("button", { name: "分析 repo" }).click();
  await expect(page.getByText("個 subagent 用 Opus")).toBeVisible();
  // 詳細在頁尾：開啟後捲到畫面內並取得焦點；關閉後回到那一列
  const detail = page.getByRole("region", { name: "Session 詳細" });
  await expect(detail).toBeInViewport();
  await expect(detail).toBeFocused();
  await page.locator(".us-detail").screenshot({ path: "test-results/usage-session.png" });
});

test("用量分析：篩選後依模型一起變，不能篩選的區塊標示為全部；匯出為篩選後的資料", async ({ page }) => {
  await login(page);
  await page.goto("/#/usage");
  const models = page.locator(".us-card").filter({ has: page.getByRole("heading", { name: /^依模型/ }) }).locator("tbody tr");
  await expect(models).toHaveCount(2);
  await expect(page.locator(".us-all")).toHaveCount(0);
  // Agent 由伺服器篩選：趨勢、tool、Skill 跟著變；模型不影響它們
  await choose(page, "Agent", "dev");
  await expect(models).toHaveCount(1);
  await expect(models).toContainText("claude-sonnet-5-5");
  await expect(page.locator(".us-all")).toHaveCount(0);
  const tools = page.locator(".us-card").filter({ has: page.getByRole("heading", { name: /^依 tool/ }) }).locator("tbody tr");
  await expect(tools).toHaveText(["Bash220"]);
  await choose(page, "模型", "claude-sonnet-5-5");
  await expect(page.locator(".us-all")).toHaveCount(4);
  const download = page.waitForEvent("download");
  await page.getByRole("button", { name: "匯出 JSON" }).click();
  const file = await download;
  expect(file.suggestedFilename()).toMatch(/^uran-usage-.+\.json$/);
  const stream = await file.createReadStream();
  let text = "";
  for await (const c of stream as AsyncIterable<Uint8Array>) text += new TextDecoder().decode(c);
  const out = JSON.parse(text) as { sessions: unknown[]; models: { model: string }[]; tools?: unknown };
  expect(out.sessions).toHaveLength(1);
  expect(out.models.map((m) => m.model)).toEqual(["claude-sonnet-5-5"]);
  expect(out.tools).toBeUndefined();
});

test("用量分析：依 Skill 合計各 Agent，篩選 Agent 時只算它的", async ({ page }) => {
  await login(page);
  await page.goto("/#/usage");
  const card = page.locator(".us-card").filter({ has: page.getByRole("heading", { name: /^依 Skill/ }) });
  const rows = card.locator("tbody tr");
  await expect(rows).toHaveCount(2);
  await expect(rows.first().locator("td")).toHaveText(["code-review", "12", "5", "1", /.+/, "dev、fps"]);
  await card.screenshot({ path: "test-results/usage-skills.png" });
  await choose(page, "Agent", "dev");
  await expect(rows.first().locator("td")).toHaveText(["code-review", "3", "3", "0", /.+/, "dev"]);
  await expect(card.locator(".us-all")).toHaveCount(0);
  await choose(page, "模型", "claude-sonnet-5-5");
  await expect(card.locator(".us-all")).toHaveText("只受期間、Agent 與 tool 篩選影響");
});

for (const [w, h] of [[1440, 900], [820, 1000], [390, 844]] as const) {
  test(`用量分析 (寬 ${w})：內容可以捲到底、不水平捲動，篩選與內容有左右留白`, async ({ page }) => {
    await page.setViewportSize({ width: w, height: h });
    await login(page);
    await page.goto("/#/usage");
    const tools = page.getByRole("heading", { name: /^依 tool/ });
    await expect(tools).toBeAttached();
    const body = page.locator(".page-body");
    expect(await body.evaluate((e) => e.scrollWidth - e.clientWidth)).toBe(0);
    const main = (await page.locator("#main").boundingBox())!;
    for (const x of [page.locator(".filters > *").first(), page.locator(".us-tile").first()]) expect((await x.boundingBox())!.x - main.x).toBeGreaterThanOrEqual(12);
    await page.mouse.move(w - 100, h / 2);
    await page.mouse.wheel(0, 3000);
    await expect(tools).toBeInViewport();
    // 標題與篩選留在原位
    await expect(page.getByRole("heading", { name: "用量分析" })).toBeInViewport();
    // 趨勢圖的時間標籤不超出圖
    const over = await page.locator(".us-trend").first().evaluate((s) => {
      const r = s.getBoundingClientRect();
      return Math.max(...[...s.querySelectorAll("text")].map((t) => t.getBoundingClientRect().right - r.right));
    });
    expect(over).toBeLessThanOrEqual(1);
    await expect(page.getByRole("img", { name: /^過去 5 小時共 [\d.]+M token：cache read .+；Cache hit \d/ })).toBeAttached();
  });
}

test("用量分析：換期間後選的 Agent 沒有用量時照樣篩選，不顯示別人的", async ({ page }) => {
  await login(page);
  await page.goto("/#/usage");
  const count = page.locator(".us-tile").filter({ hasText: "Sessions" });
  const agent = page.getByRole("combobox", { name: "Agent", exact: true });
  await choose(page, "Agent", "fps");
  await expect(count).toContainText("1");
  await page.getByRole("button", { name: "1 小時", exact: true }).click();
  await expect(count.locator(".us-v")).toHaveText("0");
  await expect(page.getByText("沒有符合的 session").first()).toBeVisible();
  await expect(page.locator(".us-table").getByText("修 CI 失敗")).toHaveCount(0);
  await expect(agent).toContainText("fps");
  await page.getByRole("button", { name: "5 小時", exact: true }).click();
  await expect(agent).toContainText("fps");
  await expect(page.locator(".us-table").getByText("分析 repo")).toBeVisible();
  await expect(count).toContainText("1");
});

test("用量分析：讀取失敗時以中文顯示並可重試", async ({ page }) => {
  let fail = true;
  // 串流推送的是假伺服器原本的資料
  await page.route("**/api/stream", (route) => route.fulfill({ status: 200, contentType: "text/event-stream", body: "" }));
  await page.route("**/api/usage?*", (r) => (fail ? r.fulfill({ status: 503, json: { error: "too many requests" } }) : r.continue()));
  await page.route("**/api/stream", (r) => r.abort());
  await login(page);
  await page.goto("/#/usage");
  const err = page.locator(".us-body").getByRole("alert");
  await expect(err).toBeVisible();
  await expect(err).not.toContainText("too many requests");
  fail = false;
  await err.getByRole("button", { name: "重試" }).click();
  await expect(page.locator(".us-tile").first()).toBeVisible();
  await expect(err).toHaveCount(0);
});

test("用量分析：session 超過列出的上限時，合計與依模型一致，篩選後標示只含列出的", async ({ page }) => {
  await login(page);
  await page.goto("/#/usage");
  const tile = (name: string) => page.locator(".us-tile").filter({ hasText: name }).locator(".us-v");
  await page.getByRole("button", { name: "30 天", exact: true }).click();
  await expect(tile("Sessions")).toHaveText("203");
  // 模型的合計：(21.731832 + 20) + 0.707
  await expect(tile("金額")).toHaveText("$42.44");
  await expect(page.getByText("前 2 個，共 203 個")).toBeVisible();
  await expect(page.getByText(/篩選只含/)).toHaveCount(0);
  await choose(page, "模型", "claude-sonnet-5-5");
  await expect(tile("Sessions")).toHaveText("1");
  await expect(page.getByText("篩選只含 token 最多的 2 個 session (共 203 個)")).toBeVisible();
});

test("用量分析：兩個 Agent 回報同一個 session id 時分開勾選", async ({ page }) => {
  await login(page);
  await page.goto("/#/usage");
  await page.getByRole("button", { name: "7 天", exact: true }).click();
  await page.getByRole("checkbox", { name: `只看 ${SID} (dev)` }).check();
  await expect(page.getByRole("checkbox", { name: `只看 ${SID} (fps)` })).not.toBeChecked();
  await expect(page.locator(".us-tile").filter({ hasText: "Sessions" }).locator(".us-v")).toHaveText("1");
  await expect(page.locator(".us-chips .us-chip")).toHaveCount(2);
});

test("關係圖：點節點看對象與次數、開啟 Thread、表格與鍵盤", async ({ page }) => {
  await login(page);
  await page.goto("/#/usage");
  const card = page.locator(".us-card").filter({ has: page.getByRole("heading", { name: /^關係圖/ }) });
  const node = (name: string) => card.getByRole("button", { name, exact: true });
  // 你、2 個主 Agent、3 個 Thread
  await expect(card.locator(".tk-node")).toHaveCount(6);
  await node("dev").click();
  await expect(card.getByRole("status")).toContainText("dev 跟 5 個對話過，共 68 次");
  await expect(card.locator(".tk-num")).toHaveCount(5);
  await node("dev").click();
  await expect(card.locator(".tk-num")).toHaveCount(0);
  await node("審 MR !42 (reviewer)").focus();
  await page.keyboard.press("Enter");
  await expect(card.getByRole("status").getByRole("link", { name: "開啟對話" })).toHaveAttribute("href", /th-/);
  await page.keyboard.press("Enter");
  // 選你與 Thread 之間的線，也能開啟對話
  await card.locator(".tk-edge").filter({ hasText: "你 找 審 MR !42" }).locator(".tk-hit").dispatchEvent("click");
  await expect(card.getByRole("status").getByRole("link", { name: "開啟對話" })).toHaveAttribute("href", /th-/);
  await card.getByText("用表格看").click();
  await expect(card.locator("tbody tr")).toHaveCount(8);
  await expect(card.locator("tbody tr").first()).toContainText("你dev34對話 34");
  // Agent 的篩選由伺服器做
  await choose(page, "Agent", "fps");
  await expect(card.locator("tbody tr")).toHaveCount(4);
});

test("關係圖：Thread 很多時收成 +N，點了只看那個 Agent；手機寬度不超出畫面", async ({ page }) => {
  const threads = Array.from({ length: 40 }, (_, i) => ({ id: `t${i}`, agent: "dev", title: `工作 ${i}`, root: i < 34 ? "main" : "lead" }));
  const list = [
    ...["main", "lead"].map((a) => ({ from: "you", to: `agent:${a}`, count: 5, last_ms: 1000, kinds: { say: 5 } })),
    ...threads.map((t, i) => ({ from: `agent:${t.root}`, to: `thread:${t.id}`, count: 1, last_ms: i + 1, kinds: { spawn: 1 } })),
  ];
  // 不讓假伺服器的推送換掉這裡的資料
  await page.route("**/api/stream", (route) => route.fulfill({ status: 200, contentType: "text/event-stream", body: "" }));
  await page.route("**/api/usage?*", async (route) => {
    // route.fetch 不會帶瀏覽器加的 Sec-Fetch-Site
    const r = await route.fetch({ headers: { ...(await route.request().allHeaders()), "sec-fetch-site": "same-origin" } });
    await route.fulfill({ response: r, json: { ...((await r.json()) as object), talks: { threads, list } } });
  });
  await login(page);
  await page.goto("/#/usage");
  const card = page.locator(".us-card").filter({ has: page.getByRole("heading", { name: /^關係圖/ }) });
  // 你、main、lead、24 個 Thread、+16
  await expect(card.locator(".tk-node")).toHaveCount(28);
  await card.getByRole("button", { name: "main 較早的 16 個 Thread" }).click();
  await expect(card.getByRole("status")).toContainText("只看 main 與它的 Thread");
  await expect(card.getByRole("button", { name: "lead", exact: true })).toHaveCount(0);
  // 已經只看它：收起來的在表格中看
  await expect(card.locator("details")).not.toHaveAttribute("open");
  await card.getByRole("button", { name: /較早的 \d+ 個 Thread/ }).click();
  await expect(card.locator("details")).toHaveAttribute("open");
  await card.getByRole("button", { name: "看全部" }).click();
  await expect(card.locator(".tk-node")).toHaveCount(28);
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(card.locator(".tk-node.thread")).toHaveCount(10);
  expect(await card.evaluate((e) => e.scrollWidth - e.clientWidth)).toBeLessThanOrEqual(0);
});
