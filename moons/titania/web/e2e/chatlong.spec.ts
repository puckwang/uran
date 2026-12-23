// 長對話：往上看舊內容時新訊息不移走正在看的；載入時不每頁重畫。

import { expect, test, type Page } from "@playwright/test";
import { settle, track } from "./settle";

async function open(page: Page, n: number, extra = "") {
  track(page);
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  const { id } = (await (await page.request.get(`/__e2e/long?n=${n}${extra}`)).json()) as { id: string };
  await page.goto(`/#/chats/${id}`);
  await expect(page.getByText(`第 ${n} 則`)).toBeVisible();
  await settle(page);
}

/** 畫面上第一則看得到的訊息 */
const firstVisible = (page: Page) =>
  page.locator(".ch-body").evaluate((b) => {
    const top = b.getBoundingClientRect().top;
    return [...b.querySelectorAll(".ch-text p:first-child")].find((p) => p.getBoundingClientRect().top >= top)?.textContent ?? "";
  });

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("長對話：往上看時新訊息不移走正在看的內容，回到最新後只留最後的項目", async ({ page }) => {
  await open(page, 400);
  const body = page.locator(".ch-body");
  await body.hover();
  await body.evaluate((b) => (b.scrollTop = 300));
  await expect(page.getByRole("button", { name: "回到最新" })).toBeVisible();
  const seen = await firstVisible(page);
  expect(seen).toMatch(/^第 10\d 則/);
  await page.request.get("/__e2e/long?push=40");
  await expect(page.getByRole("button", { name: "有新內容" })).toBeVisible();
  await expect(page.getByText("新的 440")).toBeAttached();
  expect(await firstVisible(page)).toBe(seen);
  // 往前加較早的：位置不變，再有新的也不動
  await page.getByRole("button", { name: /^顯示較早的 100 項/ }).click();
  await expect(page.getByText("第 1 則：")).toBeAttached();
  await page.getByRole("button", { name: "有新內容" }).click();
  await expect(page.getByText("新的 440")).toBeInViewport();
  await expect(page.getByRole("button", { name: "有新內容" })).toHaveCount(0);
});

test("長對話：接著讀好幾頁時不每頁重畫 (只加入最後的項目)", async ({ page }) => {
  await page.addInitScript(() => {
    const w = window as unknown as { __added: number };
    w.__added = 0;
    new MutationObserver((ms) => {
      for (const m of ms) for (const n of m.addedNodes) if (n instanceof Element) w.__added += (n.matches(".ch-i") ? 1 : 0) + n.querySelectorAll(".ch-i").length;
    }).observe(document, { subtree: true, childList: true });
  });
  await open(page, 3000);
  await expect(page.locator(".ch-i")).toHaveCount(300);
  // 每頁都重畫時每頁加入 200 項，共 3000 項
  expect(await page.evaluate(() => (window as unknown as { __added: number }).__added)).toBeLessThan(1500);
});

test("很長的對話：開啟只讀最新的幾頁，往上再讀更早的，位置不變", async ({ page }) => {
  const reads: string[] = [];
  page.on("request", (r) => {
    const u = new URL(r.url());
    if (u.pathname === "/api/chats/events") reads.push(u.searchParams.get("before") ?? "");
  });
  await open(page, 2150);
  expect(reads.filter((b) => b !== "")).toHaveLength(10);
  // 已讀到的 2000 筆先逐批顯示
  const local = page.getByRole("button", { name: /^顯示較早的/ });
  await expect(local).toContainText("還有 1700 項以上");
  while ((await local.count()) > 0) await local.click();
  await expect(page.getByText("第 151 則：")).toBeAttached();
  await expect(page.getByText("第 150 則：")).toHaveCount(0);
  await page.locator(".ch-body").evaluate((b) => (b.scrollTop = 0));
  const seen = await firstVisible(page);
  expect(seen).toMatch(/^第 151 則/);
  const more = page.getByRole("button", { name: "讀取更早的內容" });
  await more.click();
  await expect(page.getByText("第 1 則：")).toBeAttached();
  await expect(more).toHaveCount(0);
  expect(await firstVisible(page)).toBe(seen);
  // 往前加入的不算新內容
  await expect(page.getByRole("button", { name: "回到最新" })).toBeVisible();
  await expect(page.locator(".ch-i")).toHaveCount(2150);
});

test("最舊的紀錄已刪除的對話：說明開頭為什麼不見", async ({ page }) => {
  await open(page, 30);
  await expect(page.getByText(/更早的內容已刪除/)).toHaveCount(0);
  const { id } = (await (await page.request.get("/__e2e/long?n=30&drop=10")).json()) as { id: string };
  await page.goto("/#/chats");
  await page.reload();
  await page.goto(`/#/chats/${id}`);
  await expect(page.getByText("第 11 則：")).toBeVisible();
  await expect(page.getByText(/更早的內容已刪除/)).toBeVisible();
});

test("第一次讀取一直失敗：連得上後自動顯示，不必重新整理", async ({ page }) => {
  await open(page, 30);
  const { id } = (await (await page.request.get("/__e2e/long?n=20&also=1")).json()) as { id: string };
  let failed = 0;
  await page.route(/\/api\/chats\/events\?.*before=\d/, (r) => (failed < 3 ? (failed++, r.fulfill({ status: 503, json: { error: "unavailable" } })) : r.continue()));
  await page.goto(`/#/chats/${id}`);
  await expect(page.getByText("第 20 則")).toBeVisible({ timeout: 15_000 });
  expect(failed).toBe(3);
  await expect(page.getByText("unavailable")).toHaveCount(0);
});

test("往前讀到一半換到別的對話：新的對話照樣能往前讀", async ({ page }) => {
  await open(page, 2150);
  const { id } = (await (await page.request.get("/__e2e/long?n=2160&also=1")).json()) as { id: string };
  const all = async () => {
    const local = page.getByRole("button", { name: /^顯示較早的/ });
    await expect(local).toBeVisible();
    while ((await local.count()) > 0) await local.click();
  };
  const more = page.getByRole("button", { name: "讀取更早的內容" });
  await all();
  // 前一段對話的讀取一直沒有回來
  let held = 0;
  await page.route(/\/api\/chats\/events\?.*before=151$/, () => void held++);
  await more.click();
  await expect(page.getByRole("button", { name: "讀取中…" })).toBeVisible();
  await page.goto(`/#/chats/${id}`);
  await expect(page.getByText("第 2160 則")).toBeVisible();
  await all();
  await more.click();
  await expect(page.getByText("第 1 則：")).toBeAttached();
  expect(held).toBe(1);
});

test("一頁只有幾筆時 (tool 輸出多)：開啟與往前讀都接著讀到夠多", async ({ page }) => {
  await open(page, 1000, "&page=30");
  const local = page.getByRole("button", { name: /^顯示較早的/ });
  const more = page.getByRole("button", { name: "讀取更早的內容" });
  while ((await local.count()) > 0) await local.click();
  // 20 頁 × 30 筆
  await expect(page.locator(".ch-i")).toHaveCount(600);
  // 滿 200 筆為止：7 頁
  await more.click();
  await expect(page.locator(".ch-i")).toHaveCount(810);
  await expect(page.getByText("第 191 則：")).toBeAttached();
  await more.click();
  await expect(more).toHaveCount(0);
  await expect(page.getByText("第 1 則：")).toBeAttached();
  await expect(page.locator(".ch-i")).toHaveCount(1000);
});

test("離開時中間的紀錄已刪除：再開時不把前後接在一起，說明更早的已刪除", async ({ page }) => {
  await open(page, 30);
  const url = page.url();
  await page.goto("/#/tasks");
  await expect(page.locator(".ch-body")).toHaveCount(0);
  await page.request.get("/__e2e/long?push=40");
  await page.request.get("/__e2e/long?drop=50");
  await page.goto(url);
  await expect(page.getByText("新的 70")).toBeVisible();
  await expect(page.locator(".ch-i")).toHaveCount(20);
  await expect(page.getByText("第 30 則：")).toHaveCount(0);
  await expect(page.getByText(/更早的內容已刪除/)).toBeVisible();
});

test("再開記住的對話時落後太多：從最新的讀，不從停下的地方一路讀過來", async ({ page }) => {
  await open(page, 30);
  const url = page.url();
  await page.goto("/#/tasks");
  await expect(page.locator(".ch-body")).toHaveCount(0);
  await page.request.get("/__e2e/long?push=5000");
  await page.goto(url);
  await expect(page.getByText("新的 5030")).toBeVisible();
  await expect(page.getByRole("button", { name: /^顯示較早的/ })).toContainText("還有 1700 項以上");
});

test("一直開著的對話：停在最新時放掉最舊的，往上仍讀得回來", async ({ page }) => {
  await open(page, 1900);
  for (let i = 1; i <= 5; i++) {
    await page.request.get("/__e2e/long?push=1700");
    await expect(page.getByText(`新的 ${1900 + i * 1700}`)).toBeVisible({ timeout: 10_000 });
  }
  // 1900 + 5 × 1700 = 10400，超過 10000：留 5000
  const local = page.getByRole("button", { name: /^顯示較早的/ });
  await expect(local).toContainText("還有 4700 項以上");
  await expect(page.getByText("新的 10400")).toBeInViewport();
});

test("往前讀時清單剛好換掉：讀到的不接在新的前面", async ({ page }) => {
  await open(page, 2150);
  const local = page.getByRole("button", { name: /^顯示較早的/ });
  while ((await local.count()) > 0) await local.click();
  let go = () => {};
  const wait = new Promise<void>((r) => (go = r));
  await page.route(/\/api\/chats\/events\?.*before=151$/, async (r) => {
    await wait;
    await r.continue();
  });
  await page.getByRole("button", { name: "讀取更早的內容" }).click();
  await expect(page.getByRole("button", { name: "讀取中…" })).toBeVisible();
  // 落後太多：從最新的重讀
  await page.request.get("/__e2e/long?push=5000");
  await expect(page.getByText("第 151 則：")).toHaveCount(0, { timeout: 15_000 });
  // 往上看時換掉：不留在已不存在的位置 (空白)，回到最新
  await expect(page.getByText("新的 7150")).toBeInViewport();
  await expect(page.locator(".ch-i")).toHaveCount(300);
  const done = page.waitForResponse(/before=151$/);
  go();
  expect((await done).status()).toBe(200);
  await expect(page.getByRole("button", { name: "讀取中…" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^顯示較早的/ })).toContainText("還有 1700 項以上");
});

test("較早的都併進最上面的折疊列：展開的不收合；停在底部時仍跟著最新的", async ({ page }) => {
  await open(page, 1000, "&page=30&tools=1");
  const more = page.getByRole("button", { name: "讀取更早的內容" });
  const fold = page.locator("details.ch-quiet");
  await page.getByRole("button", { name: /^顯示較早的/ }).click();
  await expect(fold.locator("> summary")).toHaveText("599 個 tool 呼叫");
  await expect(page.getByRole("button", { name: "回到最新" })).toHaveCount(0);
  // 內容不到一頁高：加入後高度不變。讀取中版面變動 (視窗高度) 會先回到「跟著最新的」
  await page.route(/\/api\/chats\/events\?.*before=401$/, async (r) => {
    await new Promise((done) => setTimeout(done, 500));
    await r.continue();
  });
  await more.click();
  const size = page.viewportSize()!;
  await page.setViewportSize({ ...size, height: size.height - 40 });
  await expect(fold.locator("> summary")).toHaveText("809 個 tool 呼叫");
  await expect(page.getByRole("button", { name: "回到最新" })).toHaveCount(0);
  await page.request.get("/__e2e/long?push=40");
  await expect(page.getByText("新的 1040")).toBeInViewport();
  await fold.locator("> summary").click();
  await expect(fold).toHaveAttribute("open", "");
  // 新的 40 則把最舊的擠出畫面的範圍：先放回來
  await page.getByRole("button", { name: /^顯示較早的/ }).click();
  await expect(fold.locator("> summary")).toHaveText("809 個 tool 呼叫");
  await expect(fold).toHaveAttribute("open", "");
  await more.click();
  await expect(fold.locator("> summary")).toHaveText("999 個 tool 呼叫");
  await expect(fold).toHaveAttribute("open", "");
});

test("再開記住的對話時讀取失敗：沒有新的推送也會再讀到最新", async ({ page }) => {
  await open(page, 30);
  const url = page.url();
  await page.goto("/#/tasks");
  await expect(page.locator(".ch-body")).toHaveCount(0);
  await page.request.get("/__e2e/long?push=5000");
  let failed = 0;
  await page.route(/\/api\/chats\/events\?.*before=\d/, (r) => (failed < 2 ? (failed++, r.fulfill({ status: 409, json: { error: "the core daemon is busy; try again" } })) : r.continue()));
  await page.goto(url);
  await expect(page.getByText("新的 5030")).toBeVisible({ timeout: 15_000 });
  expect(failed).toBe(2);
});
