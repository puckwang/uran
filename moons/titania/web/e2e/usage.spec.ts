// 用量分析頁的 E2E：期間、勾選 session 只看那些、開 session 詳細 (時間軸與診斷)。API 以 page.route 回假資料。

import { expect, test, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

const tok = (input: number, output: number, cache_read: number, cache_creation: number, cache_creation_1h = 0) => ({ input, output, cache_read, cache_creation, cache_creation_1h });
const NOW = Date.now();
const SID = "2926dd8c-1234-4abc-9def-0123456789ab";
const usage = {
  from_ms: NOW - 5 * 3600_000,
  bucket_ms: 300_000,
  trend: Array.from({ length: 60 }, (_, i) => (i > 30 && i < 50 ? tok(5, 4000 + i * 50, 600_000 + i * 9000, 20_000 + (i % 7) * 15_000, 5000) : tok(0, 0, 0, 0))),
  sessions: [
    { agent: "fps", session: SID, title: "分析 repo", model: "claude-opus-5-5", first_ms: NOW - 3 * 3600_000, last_ms: NOW - 3600_000, tokens: tok(458, 301_000, 39_850_000, 1_350_000, 330_000), cost_micro_usd: 21_731_832, turns: 14, tools: 180, tool_failures: 3 },
    { agent: "dev", session: "7b1e04aa-0000-4000-8000-000000000000", title: "修 CI 失敗", model: "claude-sonnet-5-5", first_ms: NOW - 2 * 3600_000, last_ms: NOW - 1800_000, tokens: tok(40, 21_000, 620_000, 90_000), cost_micro_usd: 707_000, turns: 4, tools: 22, tool_failures: 0 },
  ],
  models: [
    { model: "claude-opus-5-5", tokens: tok(458, 301_000, 39_850_000, 1_350_000, 330_000), cost_micro_usd: 21_731_832 },
    { model: "claude-sonnet-5-5", tokens: tok(40, 21_000, 620_000, 90_000), cost_micro_usd: 707_000 },
  ],
  tools: [{ tool: "Read", count: 120, failures: 1 }, { tool: "Bash", count: 60, failures: 2 }, { tool: "Agent", count: 4, failures: 0 }],
};
const call = (i: number, context: number, cw: number, model = "claude-opus-5-5") => ({ ts_ms: NOW - 3 * 3600_000 + i * 60_000, model, tokens: tok(1, 2000, context - cw, cw), context, tools: ["Read"] });
const ctxAt = (i: number) => Math.min(330_000, 35_000 + i * 2500 + (i >= 40 ? 90_000 : 0));
const trace = (id: string, n: number, model = "claude-opus-5-5") => {
  const calls = Array.from({ length: n }, (_, i) => call(i, ctxAt(i), i === 40 ? 67_000 : 3000, model));
  return {
    id, calls, sampled: false, total: tok(300, 124_000, 16_750_000, 330_000, 330_000), cost_micro_usd: 8_471_200,
    peak_context: Math.max(...calls.map((c) => c.context)), compactions: [], large_results: [{ ts_ms: calls[40]?.ts_ms ?? NOW, tool: "Read", chars: 38_000 }],
    tools: [{ tool: "Read", count: 120, chars: 1_920_000, max_chars: 41_000 }, { tool: "Bash", count: 60, chars: 610_000, max_chars: 28_000 }], truncated: false,
  };
};

test("用量分析：總覽、只看選取的 session、session 詳細", async ({ page }) => {
  await page.route("**/api/usage?*", (r) => r.fulfill({ json: usage }));
  await page.route("**/api/usage/session?*", (r) =>
    r.fulfill({ json: { found: true, main: trace(SID, 90), subagents: [1, 2, 3, 4].map((k) => ({ ...trace(`agent-a${k}`, 30), cost_micro_usd: 3_315_000 })) } }),
  );
  await login(page);
  await page.goto("/#/usage");
  await expect(page.getByRole("heading", { name: "用量分析" })).toBeVisible();
  await expect(page.locator(".us-tile").filter({ hasText: "Cache hit" })).toContainText("96.");
  await page.screenshot({ path: "test-results/usage-overview.png", fullPage: true });
  await page.getByRole("checkbox", { name: `只看 ${SID}` }).check();
  await expect(page.locator(".us-tile").filter({ hasText: "Sessions" })).toContainText("1");
  await page.getByRole("button", { name: "分析 repo" }).click();
  await expect(page.getByText("個 subagent 用 Opus")).toBeVisible();
  await page.locator(".us-detail").screenshot({ path: "test-results/usage-session.png" });
});

test("用量分析：匯出 JSON 會下載檔案", async ({ page }) => {
  await page.route("**/api/usage?*", (r) => r.fulfill({ json: usage }));
  await login(page);
  await page.goto("/#/usage");
  const download = page.waitForEvent("download");
  await page.getByRole("button", { name: "匯出 JSON" }).click();
  const file = await download;
  expect(file.suggestedFilename()).toMatch(/^uran-usage-.+\.json$/);
});
