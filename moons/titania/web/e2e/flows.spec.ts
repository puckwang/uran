// 流程頁的 E2E (docs/web/flows.md)。假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Page } from "@playwright/test";
import { settle, track } from "./settle";

async function login(page: Page, hash = "#/flows") {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  await page.goto(`/${hash}`);
}

/** CSP 違規、頁面錯誤、style 屬性 */
async function guard(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if (m.type() === "error" && !/status of 40[09]/.test(m.text())) errors.push(m.text());
  });
  await page.addInitScript(() => {
    document.addEventListener("securitypolicyviolation", (e) => {
      (window as unknown as { __v: string[] }).__v = [...((window as unknown as { __v?: string[] }).__v ?? []), e.effectiveDirective];
    });
  });
  return async () => {
    expect(await page.evaluate(() => (window as unknown as { __v?: string[] }).__v ?? [])).toEqual([]);
    expect(errors).toEqual([]);
    expect(await page.locator("main [style], dialog [style]").count()).toBe(0);
  };
}

async function choose(page: Page, name: string, option: string) {
  await page.getByRole("combobox", { name, exact: true }).click();
  await page.getByRole("option", { name: option, exact: true }).click();
}

const node = (page: Page, name: string) => page.locator(".fl-node").filter({ hasText: name });
const panel = (page: Page) => page.locator(".fl-panel");
type Call = { op: string; def: { nodes: { id: string; name: string; x: number; y: number; agents: string[] }[]; edges: { from: string; to: string; when: string | null }[]; max_runs: number }; do: Record<string, unknown> } & Record<string, unknown>;

test.beforeEach(async ({ page, request }) => {
  await request.get("/__e2e/reset");
  track(page);
});

test.use({ actionTimeout: 5000 });

test.afterAll(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("從範本新增：改名稱、拖拉、拉線、改結果，儲存後送出的內容正確", async ({ page, request }) => {
  const done = await guard(page);
  const calls = async () => (await (await request.get("/__e2e/flow-calls")).json()) as Call[];
  await page.setViewportSize({ width: 1400, height: 900 });
  await login(page, "");
  await page.getByRole("navigation", { name: "主要" }).getByRole("link", { name: "流程", exact: true }).click();
  const card = page.getByRole("article").filter({ hasText: "標準開發" });
  await expect(card).toContainText("4 步");
  await expect(card.locator(".fl-thumb-n")).toHaveCount(4);
  await expect(card.getByRole("img", { name: /^(main|reviewer)$/ })).toHaveCount(2);
  await page.getByRole("button", { name: "新增流程" }).click();
  const dialog = page.getByRole("dialog");
  // 名稱跟著範本，已有同名的加上編號；改過的不動
  await expect(dialog.getByLabel("名稱")).toHaveValue("標準開發 2");
  await dialog.getByRole("radio", { name: /^委員會/ }).check({ force: true });
  await expect(dialog.getByLabel("名稱")).toHaveValue("委員會");
  await dialog.getByLabel("名稱").fill("新的");
  await dialog.getByRole("radio", { name: /^標準開發/ }).check({ force: true });
  await expect(dialog.getByLabel("名稱")).toHaveValue("新的");
  await dialog.getByRole("button", { name: "新增", exact: true }).click();
  await expect(page).toHaveURL(/#\/flows\/11$/);
  await expect(page.locator(".fl-node")).toHaveCount(4);
  await panel(page).getByLabel("名稱").fill("我的流程");
  // 新增步驟：還不能存，說明是哪一步
  await page.getByRole("button", { name: "新增步驟" }).click();
  await expect(page.getByRole("button", { name: "儲存" })).toBeDisabled();
  await expect(page.locator(".fl-problem")).toContainText("步驟 1：要做的事不可空白");
  await panel(page).getByLabel("要做的事", { exact: true }).fill("寫文件");
  await expect(page.locator(".fl-problem")).toContainText("還沒有下一步");
  // 從圓點拉到「結束」
  const drag = async (from: { x: number; y: number }, to: { x: number; y: number }) => {
    await page.mouse.move(from.x, from.y);
    await page.mouse.down();
    await page.mouse.move((from.x + to.x) / 2, (from.y + to.y) / 2, { steps: 4 });
    await page.mouse.move(to.x, to.y, { steps: 4 });
    await page.mouse.up();
  };
  const mid = async (l: ReturnType<Page["locator"]>) => {
    await l.scrollIntoViewIfNeeded();
    const b = (await l.boundingBox())!;
    return { x: b.x + b.width / 2, y: b.y + b.height / 2 };
  };
  await page.getByRole("button", { name: "符合畫面" }).click();
  await drag(await mid(node(page, "步驟 1").locator(".fl-port")), await mid(page.locator(".fl-end rect")));
  await expect(page.locator(".fl-problem")).toContainText("從第一步走不到這裡");
  // 人審同意後改到步驟 1：用面板的選單 (不拉線)
  await node(page, "你確認").click();
  await choose(page, "第 1 條的下一步", "步驟 1");
  await expect(page.locator(".fl-problem")).toHaveCount(0);
  // 拖拉步驟
  const at = await mid(node(page, "計畫").locator(".fl-box"));
  await drag(at, { x: at.x, y: at.y + 90 });
  // 鍵盤移動
  await node(page, "計畫").focus();
  await page.keyboard.press("ArrowLeft");
  await page.getByRole("button", { name: "儲存" }).click();
  await expect(page.getByText("已儲存")).toBeVisible();
  const saves = (await calls()).filter((c) => c.op === "save");
  expect(saves.map((c) => [c.id, c.name])).toEqual([[undefined, "新的"], [11, "我的流程"]]);
  const save = saves[1]!;
  expect(save.def.edges).toContainEqual({ from: "me", to: "s1", when: "yes" });
  expect(save.def.edges).toContainEqual({ from: "s1", to: "end", when: null });
  const plan = save.def.nodes.find((n) => n.id === "plan")!;
  expect(plan.x).toBe(-20);
  expect(plan.y).toBeGreaterThan(60);
  await page.getByRole("navigation", { name: "位置" }).getByRole("link", { name: "流程" }).click();
  await expect(page.getByRole("article")).toHaveCount(2);
  await expect(page.getByRole("link", { name: "我的流程 的詳細" })).toBeVisible();
  await done();
});

test("新增流程可以取消：取消、✕、Esc 都回到清單，什麼都沒存；空白範本直接存得了", async ({ page, request }) => {
  const done = await guard(page);
  await login(page);
  const dialog = page.getByRole("dialog");
  const leave = [() => dialog.getByRole("button", { name: "取消" }).click(), () => dialog.getByRole("button", { name: "關閉" }).click(), () => page.keyboard.press("Escape")];
  for (const go of leave) {
    await page.getByRole("button", { name: "新增流程" }).click();
    await dialog.getByLabel("名稱").fill("不要了");
    await go();
    await expect(dialog).toHaveCount(0);
    await expect(page).toHaveURL(/#\/flows$/);
    await expect(page.getByRole("article")).toHaveCount(1);
  }
  const calls = async () => (await (await request.get("/__e2e/flow-calls")).json()) as Call[];
  expect(await calls()).toEqual([]);
  await page.getByRole("button", { name: "新增流程" }).click();
  // 上次填的不留下
  await expect(dialog.getByLabel("名稱")).toHaveValue("標準開發 2");
  await dialog.getByLabel("名稱").fill(" ");
  await dialog.getByRole("button", { name: "新增", exact: true }).click();
  await expect(dialog).toContainText("不可空白");
  await dialog.getByRole("radio", { name: /^空白/ }).check({ force: true });
  await dialog.getByLabel("名稱").fill("一步");
  await dialog.getByRole("button", { name: "新增", exact: true }).click();
  await expect(page.getByRole("heading", { name: "一步" })).toBeVisible();
  await expect(page.locator(".fl-problem")).toHaveCount(0);
  expect((await calls()).map((c) => c.op)).toEqual(["save"]);
  await done();
});

test("送出中關閉新增：不換頁，存好後說明並列在清單", async ({ page }) => {
  await login(page);
  let send = () => {};
  const held = new Promise<void>((r) => (send = r));
  await page.route("**/api/flows/save", async (route) => {
    await held;
    await route.continue();
  });
  await page.getByRole("button", { name: "新增流程" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "新增", exact: true }).click();
  await page.getByRole("dialog").getByRole("button", { name: "取消" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  send();
  await expect(page.getByText("已新增 標準開發 2")).toBeVisible();
  await expect(page.getByRole("article")).toHaveCount(2);
  await expect(page).toHaveURL(/#\/flows$/);
});

test("送出中按上一頁離開：存好後不把你帶回清單", async ({ page }) => {
  await login(page, "#/flows/1");
  let send = () => {};
  const held = new Promise<void>((r) => (send = r));
  await page.route("**/api/flows/save", async (route) => {
    await held;
    await route.continue();
  });
  await page.locator("#main").getByRole("link", { name: "流程", exact: true }).click();
  await page.getByRole("button", { name: "新增流程" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "新增", exact: true }).click();
  await page.goBack();
  await page.goBack();
  await expect(page).toHaveURL(/#\/flows\/1$/);
  const saved = page.waitForResponse("**/api/flows/save");
  send();
  await (await saved).finished();
  await page.waitForTimeout(300);
  await expect(page).toHaveURL(/#\/flows\/1$/);
});

test("讀不到執行紀錄時說明並可以重試", async ({ page }) => {
  await page.route("**/api/stream", (r) => r.abort());
  await page.route("**/api/flows", (r) => r.fulfill({ status: 500, json: { error: "internal" } }));
  await login(page, "#/flows/1?section=runs");
  await expect(page.locator("#main").getByRole("button", { name: "重試" })).toBeVisible();
  await page.unroute("**/api/flows");
  await page.locator("#main").getByRole("button", { name: "重試" }).click();
  await expect(page.getByText("還沒有執行過")).toBeVisible();
});

test("改到一半：換區塊不丟掉，取消回到上次儲存的內容", async ({ page, request }) => {
  const done = await guard(page);
  await page.setViewportSize({ width: 1400, height: 900 });
  await login(page, "#/flows/1");
  await expect(page.getByRole("button", { name: "取消" })).toHaveCount(0);
  await panel(page).getByLabel("名稱").fill("改名");
  await page.getByRole("button", { name: "新增步驟" }).click();
  const menu = page.getByRole("navigation", { name: "流程的區塊" });
  await menu.getByRole("link", { name: "執行紀錄" }).click();
  await expect(page).toHaveURL(/#\/flows\/1\?section=runs$/);
  await expect(page.getByText("還沒有執行過")).toBeVisible();
  await expect(page.getByText("有未儲存的變更")).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await menu.getByRole("link", { name: "流程圖" }).click();
  await expect(page.locator(".fl-node")).toHaveCount(5);
  await page.getByRole("button", { name: "取消" }).click();
  await expect(page.locator(".fl-node")).toHaveCount(4);
  await expect(page.getByRole("heading", { name: "標準開發" })).toBeVisible();
  await expect(page.getByText("有未儲存的變更")).toHaveCount(0);
  expect(await (await request.get("/__e2e/flow-calls")).json()).toEqual([]);
  // 選著的步驟取消後不在了：面板回到流程的設定
  await expect(page.getByRole("complementary", { name: "流程的設定" })).toBeVisible();
  // 沒有改過時，重新整理讀到 Agent 改的
  await request.get("/__e2e/flow-edited");
  await page.getByRole("button", { name: "重新整理" }).click();
  await node(page, "實作").click();
  await expect(panel(page)).toContainText("由 main 寫");
  await done();
});

test("修改存好的流程：委員會、次數、連線；別的地方改過時不覆蓋；未儲存時離開會問", async ({ page, request }) => {
  const done = await guard(page);
  await page.setViewportSize({ width: 1400, height: 900 });
  await login(page, "#/flows/1");
  await expect(node(page, "委員會")).toContainText("2/2 同意");
  await node(page, "委員會").click();
  await choose(page, "幾人同意", "1");
  const first = panel(page).getByRole("textbox", { name: "結果 1" });
  await first.fill("好");
  await first.blur();
  await expect(page.locator(".fl-edge").filter({ hasText: "好" })).toHaveCount(1);
  await page.locator(".fl-edge").filter({ hasText: "好" }).locator("text").click();
  await expect(panel(page)).toContainText("委員會 → 你確認");
  await page.locator(".fl-scroll").click({ position: { x: 5, y: 5 } });
  await choose(page, "每步最多幾次", "5");
  await expect(page.getByRole("button", { name: "執行" })).toBeDisabled();
  await page.getByRole("link", { name: "排程", exact: true }).click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.getByRole("dialog").getByRole("button", { name: /留在|取消|繼續編輯/ }).first().click();
  await page.getByRole("button", { name: "儲存" }).click();
  await expect(page.getByText("已儲存")).toBeVisible();
  await expect(page.getByRole("button", { name: "執行" })).toBeEnabled();
  const calls = (await (await request.get("/__e2e/flow-calls")).json()) as Call[];
  expect(calls[0]).toMatchObject({ op: "save", id: 1, rev: 1, def: { max_runs: 5 } });
  expect(calls[0]!.def.edges).toContainEqual({ from: "review", to: "me", when: "好" });
  await done();
});

test("執行到人審：看每一步的結果，退回、再給一次、停止、繼續", async ({ page, request }) => {
  const done = await guard(page);
  await page.setViewportSize({ width: 1400, height: 900 });
  await login(page, "#/flows/1");
  await page.getByRole("button", { name: "執行" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "開始" }).click();
  await expect(dialog).toContainText("不可空白");
  await dialog.getByLabel("任務").fill("登入逾時改成 30 分鐘 <img>");
  await dialog.getByRole("button", { name: "開始" }).click();
  await expect(page).toHaveURL(/#\/flows\/run-5$/);
  await expect(node(page, "你確認")).toContainText("等你確認");
  const at = page.getByRole("navigation", { name: "位置" });
  await expect(at.getByRole("link")).toHaveText(["流程", "標準開發"]);
  // 需要你的步驟自動開啟
  await expect(panel(page).getByRole("button", { name: "同意" })).toBeVisible();
  await node(page, "委員會").click();
  await expect(panel(page)).toContainText("沒有測試 <script>");
  await expect(panel(page).getByRole("link", { name: "開啟 main 第 1 次的對話" })).toHaveAttribute("href", /#\/chats\/0f8fad5b/);
  await expect(page.locator(".fl-edge.done")).toHaveCount(4);
  await node(page, "你確認").click();
  await panel(page).getByRole("textbox").fill("時間還是 15 分鐘");
  await panel(page).getByRole("button", { name: "退回" }).click();
  await expect(node(page, "實作")).toContainText("到次數上限");
  await panel(page).getByRole("button", { name: "再給一次" }).click();
  await expect(node(page, "實作")).toContainText("進行中");
  await page.getByRole("button", { name: "停止" }).click();
  await page.getByRole("button", { name: "繼續" }).click();
  await page.getByRole("button", { name: "修改這次的流程" }).click();
  // 進行中的步驟不能刪除
  await node(page, "實作").click();
  await expect(panel(page).getByRole("button", { name: "刪除步驟" })).toBeDisabled();
  await page.locator(".fl-scroll").click({ position: { x: 5, y: 5 } });
  await choose(page, "每步最多幾次", "9");
  await page.getByRole("button", { name: "套用" }).click();
  await expect(page.getByRole("button", { name: "停止" })).toBeVisible();
  const calls = (await (await request.get("/__e2e/flow-calls")).json()) as Call[];
  expect(calls.map((c) => (c.op === "act" ? c.do.action : c.op))).toEqual(["start", "decide", "retry", "stop", "resume", "edit"]);
  expect(calls[1]!.do).toEqual({ action: "decide", node: "me", yes: false, note: "時間還是 15 分鐘" });
  await done();
});

const MAIN = "00000000-0000-4000-8000-000000000001";
const STEP = "0f8fad5b-d9cb-469f-a165-70867728950e";
const card = (page: Page) => page.getByRole("region", { name: "流程 標準開發" });

test("在對話中以 /流程 開始：進度卡、右分割看步驟、在卡上同意；清單不列步驟", async ({ page, request }) => {
  const done = await guard(page);
  await request.get("/__e2e/coordinator");
  await page.setViewportSize({ width: 1400, height: 900 });
  await login(page, `#/chats/${MAIN}`);
  const box = page.getByRole("textbox", { name: "下一句" });
  await box.fill("/");
  await expect(page.getByRole("listbox", { name: "流程與 Skill" }).getByRole("option", { name: "標準開發" })).toHaveCount(1);
  await box.press("Escape");
  await expect(page.getByRole("listbox", { name: "流程與 Skill" })).toHaveCount(0);
  await box.fill("/流");
  await box.press("Enter");
  await expect(box).toHaveValue("/流程 標準開發 ");
  await expect(page.getByRole("listbox", { name: "流程與 Skill" })).toHaveCount(0);
  // 沒寫任務：不送出，內容還在
  await box.press("Enter");
  await expect(page.getByText("寫下任務")).toBeVisible();
  await box.fill("/流程 沒有這個 做事");
  await box.press("Enter");
  await expect(page.getByText("找不到這個流程")).toBeVisible();
  await box.fill("/流程 標準開發 登入逾時改成 30 分鐘 <img>");
  await box.press("Enter");
  await expect(card(page)).toContainText("登入逾時改成 30 分鐘 <img>");
  await expect(card(page).getByRole("listitem")).toHaveCount(4);
  await expect(card(page).getByRole("listitem").nth(1)).toContainText("補了 3 個測試");
  await expect(card(page).getByRole("listitem").nth(1)).toContainText("第 2 次");
  const nav = page.getByRole("navigation", { name: "主要" });
  await expect(nav.getByRole("link", { name: /流程等你/ })).toBeVisible();
  await expect(nav.getByText("標準開發：實作")).toHaveCount(0);
  // 步驟的對話開在右分割，對話還在左邊
  await card(page).getByRole("link", { name: /實作/ }).click();
  await expect(page).toHaveURL(new RegExp(`${MAIN}\\?side=${STEP}$`));
  await expect(page.getByRole("region", { name: "步驟" })).toContainText("補了 3 個測試");
  await expect(card(page)).toBeVisible();
  // 整頁的步驟可以回到原本的對話
  await page.goto(`/#/chats/${STEP}`);
  await page.getByRole("link", { name: "對話", exact: true }).click();
  await expect(page).toHaveURL(new RegExp(`${MAIN}$`));
  await card(page).getByRole("textbox").fill("可以");
  await card(page).getByRole("button", { name: "同意" }).click();
  await expect(card(page)).toContainText("完成");
  await expect(card(page).getByRole("button")).toHaveCount(0);
  await expect(nav.getByRole("link", { name: /流程等你/ })).toHaveCount(0);
  // 紀錄已刪除的只留名稱
  await request.get("/__e2e/flow-gone");
  await page.reload();
  await expect(card(page)).toContainText("紀錄已不存在");
  const calls = (await (await request.get("/__e2e/flow-calls")).json()) as Call[];
  expect(calls).toEqual([
    { op: "start", id: 1, text: "登入逾時改成 30 分鐘 <img>", chat: MAIN },
    { op: "act", id: 5, do: { action: "decide", node: "me", yes: true, note: "可以" } },
  ]);
  await settle(page);
  await done();
});

test("步驟等你回答時列在全部對話 (鈴鐺的「回答」連到這裡)", async ({ page, request }) => {
  await request.get("/__e2e/coordinator");
  await page.setViewportSize({ width: 1400, height: 900 });
  await login(page, `#/chats/${MAIN}`);
  const box = page.getByRole("textbox", { name: "下一句" });
  await box.fill("/流程 標準開發 修登入");
  await box.press("Enter");
  await expect(card(page)).toBeVisible();
  await page.goto("/#/chats");
  const step = page.getByRole("list", { name: "對話", exact: true }).getByRole("link", { name: /標準開發：實作/ });
  await expect(page.getByRole("heading", { name: "全部對話" })).toBeVisible();
  await expect(step).toHaveCount(0);
  await request.get("/__e2e/flow-asks");
  await expect(step).toBeVisible();
});

test("從流程頁開始的執行在清單上是一列，標題是任務", async ({ page }) => {
  const done = await guard(page);
  await page.setViewportSize({ width: 1400, height: 900 });
  await login(page, "#/flows/1");
  await page.getByRole("button", { name: "執行" }).click();
  await page.getByRole("dialog").getByLabel("任務").fill("修登入");
  await page.getByRole("dialog").getByRole("button", { name: "開始" }).click();
  await expect(page).toHaveURL(/run-5$/);
  await page.goto("/#/chats");
  const row = page.getByRole("navigation", { name: "主要" }).getByRole("link", { name: "修登入，流程「標準開發」，等你" });
  await row.click();
  await expect(page).toHaveURL(/#\/flows\/run-5$/);
  await done();
});

test("Agent 改過的流程：版本列出誰改了什麼，還原後換回內容；還沒儲存時不能還原", async ({ page, request }) => {
  const done = await guard(page);
  await request.get("/__e2e/flow-edited");
  await login(page, "#/flows/1");
  const menu = page.getByRole("navigation", { name: "流程的區塊" });
  const map = () => menu.getByRole("link", { name: "流程圖" }).click();
  const history = () => menu.getByRole("link", { name: "版本" }).click();
  await history();
  const versions = page.getByRole("region", { name: /版本$/ });
  await expect(versions).toHaveCount(3);
  await expect(versions.first()).toContainText("「實作」要做的事改了");
  await versions.first().getByText("還有 2 項").click();
  await expect(versions.first()).toContainText("「Plan」改名為「計畫」");
  await map();
  await node(page, "實作").click();
  await expect(panel(page)).toContainText("由 main 寫");
  await panel(page).getByLabel("可以改這個流程", { exact: true }).check();
  await expect(panel(page)).toContainText("其他步驟不用問你就能改");
  await history();
  await expect(versions.nth(1).getByRole("button", { name: "還原" })).toBeDisabled();
  await page.getByRole("button", { name: "儲存" }).click();
  await expect(page.getByText("已儲存")).toBeVisible();
  const calls = async () => (await (await request.get("/__e2e/flow-calls")).json()) as Call[];
  expect((await calls()).at(-1)!.def.nodes[1]).toMatchObject({ edits: true, by: "main" });
  await versions.nth(1).getByRole("button", { name: "還原" }).click();
  await expect(page.getByText(/^已還原到/)).toBeVisible();
  expect((await calls()).at(-1)).toMatchObject({ op: "restore", id: 1, rev: 3, to: 1 });
  await map();
  await node(page, "實作").click();
  await expect(panel(page)).not.toContainText("由 main 寫");
  await page.goto("/#/approvals");
  const card = page.getByRole("article").or(page.getByRole("listitem")).filter({ hasText: "改流程「標準開發」" }).first();
  await expect(card).toContainText("高風險");
  await expect(card).toContainText("會改到由你做的步驟「你確認」");
  await expect(card).toContainText("新增「部署」，由 auto-1 做");
  await settle(page);
  await done();
});

test("回顧提出的流程：核准卡片列出步驟，連到根據的對話；Agent 頁可以關掉", async ({ page, request }) => {
  const done = await guard(page);
  await login(page);
  const ids = (await (await request.get("/__e2e/flow-learned")).json()) as string[];
  await page.goto("/#/approvals");
  const card = page.getByRole("article").or(page.getByRole("listitem")).filter({ hasText: "新增流程「計畫、實作、審查」" }).first();
  const steps = card.getByRole("list", { name: "步驟" }).getByRole("listitem");
  await expect(steps).toHaveText(["寫計畫main", "你看計畫你", "實作auto-1", "審查main"]);
  await expect(card.locator(".ap-chats a")).toHaveText(["修正登入逾時", "匯出報表成 CSV", "通知可以關閉"]);
  await expect(card.locator(".ap-chats a").first()).toHaveAttribute("href", `#/chats/${ids[0]}`);
  await settle(page);

  await page.goto("/#/agents/main?section=run");
  const on = page.getByRole("switch", { name: "從對話學流程" });
  await expect(on).toBeChecked();
  await on.click();
  await page.getByRole("button", { name: "儲存" }).click();
  await expect(page.getByText("已儲存").first()).toBeVisible();
  await page.reload();
  await expect(on).not.toBeChecked();
  await settle(page);
  await done();
});

test.describe("手機", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
  test("清單與畫布分開；點步驟用選單選下一步；頁面不左右捲", async ({ page }) => {
    const done = await guard(page);
    await login(page);
    await page.getByRole("button", { name: "新增流程" }).tap();
    expect(await page.getByRole("dialog").evaluate((e) => e.scrollWidth - e.clientWidth)).toBeLessThanOrEqual(0);
    await page.getByRole("dialog").getByRole("button", { name: "取消" }).tap();
    await page.getByRole("link", { name: "標準開發 的詳細" }).tap();
    await expect(page.getByRole("article")).toHaveCount(0);
    await page.getByRole("link", { name: "回到上一層" }).tap();
    await page.getByRole("link", { name: "標準開發 的詳細" }).tap();
    await node(page, "計畫").tap();
    await choose(page, "第 1 條的下一步", "委員會");
    await expect(page.locator(".fl-problem")).toHaveCount(0);
    const wide = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    expect(wide).toBeLessThanOrEqual(0);
    await settle(page);
    await done();
  });

  test("進度卡：點步驟換頁，返回鈕回到對話；不左右捲", async ({ page, request }) => {
    const done = await guard(page);
    await request.get("/__e2e/coordinator");
    await login(page, `#/chats/${MAIN}`);
    const box = page.getByRole("textbox", { name: "下一句" });
    await box.fill(" /flow 標準開發 修登入");
    await page.getByRole("button", { name: "送出" }).tap();
    await expect(card(page).getByRole("button", { name: "同意" })).toBeVisible();
    const wide = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    expect(wide).toBeLessThanOrEqual(0);
    await card(page).getByRole("link", { name: /實作/ }).tap();
    await expect(page).toHaveURL(new RegExp(`chats/${STEP}$`));
    await page.getByRole("link", { name: "對話", exact: true }).tap();
    await expect(card(page)).toBeVisible();
    await settle(page);
    await done();
  });
});
