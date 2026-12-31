// 鍵盤焦點與連按：核准處理後移到下一筆、對話的允許、新對話、右分割與選單開的對話框、送出中的按鈕；
// 審查回覆的草稿與讀取失敗、瀏覽器分頁標題

import { expect, test, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

const reset = async ({ request }: { request: { get: (u: string) => Promise<unknown> } }) => {
  await request.get("/__e2e/approvals?reset=1");
  await request.get("/__e2e/reset");
};
test.beforeEach(reset);
test.afterEach(reset);

const decided = async (page: Page) => ((await (await page.request.get("/__e2e/decided")).json()) as { id: number; verb: string }[]).map((d) => d.id);

test("核准：連按兩下只處理第一筆；停一下後可以處理下一筆", async ({ page }) => {
  await page.request.get("/__e2e/approvals?many=6");
  await login(page);
  await page.goto("/#/approvals?kind=package");
  const first = page.locator(".ap-card").first();
  const btn = first.getByRole("button", { name: "核准", exact: true });
  await expect(first).toContainText("pkg-0");
  const before = await decided(page);
  const b = (await btn.boundingBox())!;
  const [x, y] = [b.x + b.width / 2, b.y + b.height / 2];
  await page.mouse.click(x, y);
  // 下一筆一補上來就按
  await page.waitForFunction(() => document.querySelector(".ap-card")?.textContent?.includes("pkg-1"), null, { polling: "raf" });
  await page.mouse.click(x, y);
  await page.waitForTimeout(700);
  expect((await decided(page)).slice(before.length)).toEqual([100]);
  await page.mouse.click(x, y);
  await expect.poll(async () => (await decided(page)).slice(before.length)).toEqual([100, 101]);
});

test("核准：鍵盤處理後焦點在下一筆的標題，最後一筆處理後在上一筆", async ({ page }) => {
  await page.request.get("/__e2e/approvals?many=3");
  await login(page);
  await page.goto("/#/approvals?kind=package");
  const card = (n: number) => page.locator(".ap-card").filter({ hasText: `npm 套件 pkg-${n}` });
  await card(0).getByRole("button", { name: "核准", exact: true }).focus();
  await page.keyboard.press("Enter");
  await expect(card(0)).toHaveCount(0);
  await expect(card(1).locator("h2")).toBeFocused();
  // 補上來的按鈕先停用一下
  await expect(card(2).getByRole("button", { name: "拒絕" })).toBeEnabled();
  await card(2).getByRole("button", { name: "拒絕" }).focus();
  await page.keyboard.press("Enter");
  await expect(card(2)).toHaveCount(0);
  await expect(card(1).locator("h2")).toBeFocused();
  await card(1).getByRole("button", { name: "拒絕" }).focus();
  await page.keyboard.press("Enter");
  await expect(card(1)).toHaveCount(0);
  await expect(page.locator(".ap-list")).toBeFocused();
});

test("送出中的按鈕保留焦點，再按不重複送出", async ({ page }) => {
  await login(page);
  await page.goto("/#/tasks");
  const refresh = page.getByRole("button", { name: "重新整理" });
  await page.request.get("/__e2e/delay?method=GET&path=/api/tasks&ms=600");
  await refresh.focus();
  await page.keyboard.press("Enter");
  await expect(refresh).toHaveAttribute("aria-busy", "true");
  await expect(refresh).toBeDisabled();
  await expect(refresh).toBeFocused();
  await expect(refresh).toBeEnabled();
  await expect(refresh).toBeFocused();
  await page.request.get("/__e2e/delay?clear=1");

  // 對話框的送出：送出中按 Enter 不再送一次
  await page.request.get("/__e2e/requests?clear=1");
  await page.request.get("/__e2e/delay?method=POST&path=/api/tasks&ms=600");
  await page.getByRole("button", { name: "新增", exact: true }).click();
  const dlg = page.getByRole("dialog", { name: "新增任務" });
  await dlg.getByLabel("標題").fill("只建立一次");
  await page.keyboard.press("Enter");
  await expect(dlg.locator("button[type=submit]")).toHaveAttribute("aria-busy", "true");
  await page.keyboard.press("Enter");
  await expect(dlg).toBeHidden();
  const posts = ((await (await page.request.get("/__e2e/requests")).json()) as { method: string; path: string }[]).filter((r) => r.method === "POST" && r.path === "/api/tasks");
  expect(posts).toHaveLength(1);
  await page.request.get("/__e2e/delay?clear=1");
});

test("對話：開始後不自動進入輸入框；允許後焦點在詢問的卡片", async ({ page }) => {
  await login(page);
  await page.goto("/#/chats/new");
  await page.getByRole("textbox", { name: "第一句" }).fill("改 README");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/#\/chats\/[0-9a-f-]{36}$/);
  await expect(page.getByRole("textbox", { name: "下一句" })).not.toBeFocused();
  await page.getByRole("textbox", { name: "下一句" }).fill("接著打");
  await expect(page.getByRole("textbox", { name: "下一句" })).toHaveValue("接著打");
  const allow = page.getByRole("button", { name: "允許", exact: true });
  await expect(allow).toBeVisible({ timeout: 15_000 });
  await allow.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("region", { name: "權限詢問：已允許" })).toBeFocused();
});

test("對話：右分割開關時焦點跟著移動；選單開的對話框關閉後回到「⋯」", async ({ page }) => {
  await page.request.get("/__e2e/coordinator");
  await login(page);
  const { main } = (await (await page.request.get("/__e2e/coordinator")).json()) as { main: string };
  await page.goto(`/#/chats/${main}`);
  const card = page.locator(".co-board a.co-card").first();
  await expect(card).toBeVisible();
  const to = (await card.getAttribute("href"))!;
  await card.focus();
  await page.keyboard.press("Enter");
  await expect(page.locator("#ch-side h2")).toBeFocused();
  await page.getByRole("link", { name: "全部 Thread" }).focus();
  await page.keyboard.press("Enter");
  await expect(page.locator(`.co-board a.co-card[href="${to}"]`)).toBeFocused();

  const more = page.getByRole("button", { name: "對話操作", exact: true });
  for (const name of ["改名", "封存"]) {
    await more.focus();
    await page.keyboard.press("Enter");
    await page.getByRole("menuitem", { name }).focus();
    await page.keyboard.press("Enter");
    await expect(page.getByRole("dialog")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(more, name).toBeFocused();
  }
  // 封存後在輸入框的位置取消封存，焦點移到輸入框
  await more.click();
  await page.getByRole("menuitem", { name: "封存" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "封存", exact: true }).click();
  await page.getByRole("button", { name: "取消封存" }).click();
  await expect(page.getByRole("textbox", { name: "下一句" })).toBeFocused();
});

test("審查回覆：改過的內容關閉前先問；讀取中與讀取失敗", async ({ page }) => {
  await page.request.get("/__e2e/approvals?reply=1");
  await login(page);
  let fail = true;
  await page.route("**/api/approvals/30/reply", async (r) => {
    if (!fail) return r.continue();
    await new Promise((x) => setTimeout(x, 400));
    return r.fulfill({ status: 502, json: { error: "oberon is not connected" } });
  });
  await page.goto("/#/approvals?kind=reply");
  await page.getByRole("button", { name: "審查並核准" }).click();
  const dlg = page.getByRole("dialog", { name: "審查回覆" });
  await expect(dlg.getByText("讀取回覆中")).toBeAttached();
  await expect(dlg.getByRole("button", { name: "重試" })).toBeVisible();
  fail = false;
  await dlg.getByRole("button", { name: "重試" }).click();
  await dlg.getByRole("button", { name: "編輯", exact: true }).click();
  await dlg.getByLabel("回覆內容").fill("改過的回覆");
  await page.keyboard.press("Escape");
  const ask = page.getByRole("dialog", { name: "關閉審查" });
  await expect(ask).toBeVisible();
  await ask.getByRole("button", { name: "取消" }).click();
  await expect(dlg.getByLabel("回覆內容")).toHaveValue("改過的回覆");
  await dlg.getByRole("button", { name: "關閉" }).click();
  await ask.getByRole("button", { name: "放棄修改" }).click();
  await expect(dlg).toBeHidden();
  // 沒有改過：直接關閉
  await page.getByRole("button", { name: "審查並核准" }).click();
  await expect(dlg.getByRole("button", { name: "編輯", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(dlg).toBeHidden();
  await expect(ask).toHaveCount(0);
});

test("瀏覽器分頁標題含目前的區、Agent 與對話；設定頁有目前區的 H2", async ({ page }) => {
  await page.request.get("/__e2e/coordinator");
  await login(page);
  const title = (t: string) => expect(page).toHaveTitle(new RegExp(`^(\\(\\d+\\) )?${t} · uran$`));
  await page.goto("/#/settings");
  await title("一般 · 設定");
  await page.goto("/#/settings/network");
  await title("網路白名單 · 設定");
  await expect(page.getByRole("heading", { level: 2, name: "網路白名單" })).toBeAttached();
  await page.goto("/#/agents");
  await title("管理 Agent");
  await page.goto("/#/agents/main");
  await title("main · Agent");
  await page.goto("/#/tasks");
  await title("任務");
  const { main } = (await (await page.request.get("/__e2e/coordinator")).json()) as { main: string };
  await page.goto(`/#/chats/${main}`);
  await title("v0.3 衝刺.* · 對話");
});
