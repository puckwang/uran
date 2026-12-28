// 送出前的審核 (docs/web/reviews.md)。假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type APIRequestContext, type Page } from "@playwright/test";
import { track } from "./settle";

async function open(page: Page, request: APIRequestContext, q = "") {
  const { main } = (await (await request.get(`/__e2e/reviews${q}`)).json()) as { main: string };
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  await page.goto(`/#/chats/${main}`);
}
const calls = async (request: APIRequestContext) => (await (await request.get("/__e2e/reviews?calls")).json()) as Record<string, unknown>[];
const card = (page: Page) => page.getByRole("region", { name: "審核 group/app!128" });
const modal = (page: Page) => page.getByRole("dialog", { name: "審核" });

test.beforeEach(async ({ page, request }) => {
  await request.get("/__e2e/reset");
  track(page);
});
test.use({ actionTimeout: 5000 });
test.afterAll(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("一次看一則：採用、略過、編輯，最後一次送出；處理完留一行", async ({ page, request }) => {
  await open(page, request);
  await expect(card(page)).toContainText("group/app!128：4 則留言");
  await card(page).getByRole("button", { name: "審核", exact: true }).click();
  const m = modal(page);
  await expect(m).toContainText("第 1 項，共 4 項");
  // 留言的那一行與前後文
  await expect(m.locator(".rv-code .rv-at")).toContainText("return None");
  await expect(m.locator(".rv-body strong")).toContainText("過期時不應該回傳");
  await m.getByRole("button", { name: "採用" }).click();
  // 內容當成文字，不執行 HTML
  await expect(m).toContainText("第 2 項，共 4 項");
  await expect(m).toContainText("<img src=x>");
  expect(await m.locator("img").count()).toBe(0);
  await m.getByRole("button", { name: "略過" }).click();
  // 回覆：看得到原本的留言
  await expect(m.locator(".rv-replied")).toContainText("這會不會影響 release 分支？");
  await m.getByRole("button", { name: "編輯" }).click();
  const box = m.getByRole("textbox", { name: "留言內容" });
  await box.fill("glpat-abc");
  await m.getByRole("button", { name: "儲存" }).click();
  await expect(m.getByRole("alert")).toContainText("第 1 行像金鑰");
  await box.fill("不影響，已確認。");
  await m.getByRole("button", { name: "儲存" }).click();
  await expect(m.locator(".rv-body")).toHaveText("不影響，已確認。");
  await m.getByRole("button", { name: "採用" }).click();
  await m.getByRole("button", { name: "採用" }).click();
  // 一覽：可以點回去看
  await expect(m.locator(".rv-list li")).toHaveText([/採用.*過期時不應該回傳.*session\.py:42/, /略過.*重試沒有上限.*retry\.py:18/, /採用.*不影響.*回覆/, /採用.*整體沒問題.*審查的總結/]);
  await m.getByRole("button", { name: "送出 3 項" }).click();
  await expect(m).toHaveCount(0);
  await expect(card(page)).toHaveCount(0);
  const line = page.locator(".rv-line");
  await expect(line).toContainText("已送出 3 則留言，略過 1 項");
  await line.getByRole("button", { name: "查看" }).click();
  await expect(page.getByRole("dialog", { name: "已送出 3 則留言，略過 1 項" }).locator(".rv-done")).toHaveCount(4);
  const sent = await calls(request);
  expect(sent.filter((c) => "text" in c).map((c) => [c.id, c.text])).toEqual([
    [43, "glpat-abc"],
    [43, "不影響，已確認。"],
  ]);
  expect((sent[sent.length - 1] as { items: { id: number }[] }).items.map((i) => i.id)).toEqual([41, 42, 43, 44]);
});

test("看到一半關閉：決定還在，接著看下一則；沒存的修改先問", async ({ page, request }) => {
  await open(page, request);
  await card(page).getByRole("button", { name: "審核", exact: true }).click();
  const m = modal(page);
  await m.getByRole("button", { name: "採用" }).click();
  await expect(m).toContainText("第 2 項，共 4 項");
  await m.getByRole("button", { name: "編輯" }).click();
  await m.getByRole("textbox", { name: "留言內容" }).fill("改到一半");
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "放棄修改" }).click();
  await expect(m).toHaveCount(0);
  await page.reload();
  await card(page).getByRole("button", { name: "繼續審核" }).click();
  await expect(m).toContainText("第 2 項，共 4 項");
  await expect(m.locator(".rv-body")).toContainText("重試沒有上限");
});

test("沒送出去的留在卡片並寫原因；手機放得下", async ({ page, request }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, request);
  const issue = page.getByRole("region", { name: "審核 group/app#57" });
  await expect(issue).toContainText("沒有送出");
  await card(page).getByRole("button", { name: "審核", exact: true }).click();
  const m = modal(page);
  await expect(m.getByRole("button", { name: "採用" })).toBeInViewport({ ratio: 1 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});

test("label 與 reviewer 的變更：在留言之後一起看，只採用勾選的", async ({ page, request }) => {
  await open(page, request, "?changes");
  await expect(card(page)).toContainText("1 則留言、3 個 label、1 位 reviewer");
  await card(page).getByRole("button", { name: "審核", exact: true }).click();
  const m = modal(page);
  await m.getByRole("button", { name: "採用" }).click();
  await expect(m).toContainText("第 2 項，共 2 項");
  const labels = m.getByRole("region", { name: "Label" });
  await expect(labels.locator(".rv-now")).toHaveText("現在needs-reviewbug");
  // 會讓 bot 開始新任務的寫出來
  await expect(labels.locator(".rv-ch-r", { hasText: "uran" })).toContainText("bot 會開始新任務");
  await expect(m.getByRole("region", { name: "Reviewer" })).toContainText("加上alice");
  await labels.getByRole("checkbox", { name: /uran/ }).uncheck();
  await m.getByRole("button", { name: "採用 3 項" }).click();
  await m.getByRole("button", { name: "送出 4 項" }).click();
  await expect(m).toHaveCount(0);
  await expect(page.locator(".rv-line")).toContainText("已送出 1 則留言、2 個 label、1 位 reviewer，略過 1 項");
  const sent = await calls(request);
  expect(sent.filter((c) => "keep" in c).map((c) => [c.id, c.choice, c.keep])).toEqual([
    [46, "send", { add: [0], remove: [0] }],
    [47, "send", { add: [0], remove: [] }],
  ]);
});
