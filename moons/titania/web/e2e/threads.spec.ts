// Thread 與核准：第 2 層 Thread 的面板與通知、左側清單標出 Thread 在等你、並排時各顯示各的待核准、
// 停止與封存前列出後果、主對話代核准的倒數、要注意的通知列入待辦、審查回覆的草稿換頁前先確認

import { expect, test, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

/** CSP 違規、頁面錯誤、alert、style 屬性 (測試刻意觸發的 409 以外不可有 console 錯誤) */
async function guard(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if ((m.type() === "error" || m.type() === "warning") && !/status of 409/.test(m.text())) errors.push(m.text());
  });
  page.on("dialog", async (d) => {
    errors.push(`dialog: ${d.message()}`);
    await d.dismiss();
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


const reset = async ({ request }: { request: { get: (u: string) => Promise<unknown> } }) => {
  await request.get("/__e2e/approvals?reset=1");
  await request.get("/__e2e/reset");
};
test.beforeEach(reset);
test.afterEach(reset);

const LEAD = "00000000-0000-4000-8000-000000000001";

async function nested(page: Page): Promise<{ middle: string; leaf: string; same: string }> {
  await page.request.get("/__e2e/coordinator");
  return (await (await page.request.get("/__e2e/nested")).json()) as { middle: string; leaf: string; same: string };
}

test("主對話閒置、Thread 在執行：收合時標轉圈與段數，展開後由 Thread 自己標；分群、手機與全部對話相同", async ({ page }) => {
  const done = await guard(page);
  // held=1：兩段 Thread 都在執行，沒有等你的
  await page.request.get("/__e2e/coordinator?held=1");
  await login(page);
  const lead = page.locator(`.navc-row[href="#/chats/${LEAD}"]`);
  const runs = lead.locator(".navc-runs");
  await expect(lead.locator(".av-ring-idle")).toHaveCount(1);
  await expect(runs.locator("[aria-hidden]").last()).toHaveText("2");
  await expect(lead).toHaveAttribute("aria-label", /閒置，2 段 Thread 執行中/);
  // 沒有 Thread 在執行的主對話不標
  await expect(page.locator(".navc-runs")).toHaveCount(1);
  await page.getByRole("button", { name: /^展開 Thread：v0\.3/ }).click();
  await expect(runs).toHaveCount(0);
  await page.getByRole("button", { name: /^收合 Thread：v0\.3/ }).click();
  await expect(runs).toHaveCount(1);
  // 篩選後只列出其中一段：標沒列出的那段
  await page.getByRole("button", { name: "篩選對話" }).click();
  await page.getByRole("menuitemradio", { name: "main" }).click();
  await page.getByRole("button", { name: /^展開 Thread：v0\.3/ }).click();
  await expect(runs.locator("[aria-hidden]").last()).toHaveText("1");
  await page.getByRole("button", { name: "篩選對話" }).click();
  await page.getByRole("menuitemradio", { name: "所有 Agent" }).click();
  await page.getByRole("button", { name: "篩選對話" }).click();
  await page.getByRole("menuitemcheckbox", { name: "依 Agent 分群" }).click();
  await expect(page.locator(".navc-sec").first().locator(".navc-runs")).toHaveCount(1);
  await page.goto("/#/chats");
  await expect(page.locator(".ch-row", { hasText: "v0.3 衝刺" }).locator(".navc-runs")).toContainText("2 段 Thread 執行中");
  await expect(page.locator(".ch-row .navc-runs")).toHaveCount(1);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole("button", { name: "開啟導覽" }).click();
  await expect(runs).toBeVisible();
  await done();
});

test("開過 Thread 的 Thread：有自己的 Thread 面板，喚醒通知顯示標題與「請求核准」；左側的主對話標「Thread 等你」", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const done = await guard(page);
  const { middle, leaf } = await nested(page);
  await login(page);
  // 有 Thread 等你：主對話排第一並展開；收合後標在主對話
  const first = page.locator(".navc-rows").first().locator(".navc-row").first();
  await expect(first).toHaveAttribute("href", `#/chats/${LEAD}`);
  await expect(first.locator(".navc-wait")).toHaveCount(0);
  await page.getByRole("button", { name: /^收合 Thread：v0\.3/ }).click();
  await expect(first.locator(".navc-wait")).toHaveText("Thread 等你");
  await page.goto(`/#/chats/${middle}`);
  const wakes = page.locator(".rp");
  await expect(wakes).toHaveCount(2);
  await expect(wakes.nth(0)).toContainText("查 limit 的用法");
  await expect(wakes.nth(0)).toContainText("等你回答");
  await expect(wakes.nth(1)).toContainText("查 limit 的用法");
  await expect(wakes.nth(1)).toContainText("請求核准");
  await expect(page.getByRole("link", { name: "主對話", exact: true })).toHaveAttribute("href", `#/chats/${LEAD}`);
  // 有 Thread 等你：面板自動展開，只列它自己開的
  const board = page.getByRole("complementary", { name: "Thread" });
  await expect(board.locator(".co-card")).toHaveCount(1);
  await board.locator(".co-card").click();
  await expect(page).toHaveURL(new RegExp(`#/chats/${middle}\\?side=${leaf}$`));
  // 在主對話的側欄看這段 Thread：通知一樣有標題
  await page.goto(`/#/chats/${LEAD}?side=${middle}`);
  await expect(page.locator("#ch-side .rp").first()).toContainText("查 limit 的用法");
  // 沒開過 Thread 的 Thread：沒有面板
  await page.goto(`/#/chats/${leaf}`);
  await expect(page.getByRole("link", { name: "主對話", exact: true })).toHaveAttribute("href", `#/chats/${middle}`);
  await expect(page.locator(".cs-toggle")).toHaveCount(0);
  await done();
});

test("對話清單依層級縮排 Thread：全部對話與左側清單都緊接在開它的那段底下", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const done = await guard(page);
  await page.request.get("/__e2e/coordinator");
  await page.request.get("/__e2e/nested?deep=1");
  await login(page);
  const nav = page.getByRole("navigation", { name: "主要" });
  await page.goto("/#/chats");
  const chain = ["審 MR !42，重點看權限檢查", "查 limit 的用法", "列出呼叫 limit 的端點"];
  for (const [list, item, text] of [
    [page.locator(".ch-all-rows").first(), "li", ".ch-row-t"],
    [nav.locator(".navc-rows").first(), ".navc-li", ".navc-row-t"],
  ] as const) {
    const rows = list.locator(item);
    await expect(rows.filter({ hasText: chain[2]! })).toHaveCount(1);
    const titles = await rows.locator(text).allInnerTexts();
    const at = titles.findIndex((t) => t.includes(chain[0]!));
    expect(at).toBeGreaterThan(0);
    chain.forEach((t, i) => expect(titles[at + i]).toContain(t));
    // 每一層比上一層更靠右
    const x = async (i: number) => (await rows.nth(i).locator(text).boundingBox())!.x;
    const xs = [await x(0), await x(at), await x(at + 1), await x(at + 2)];
    expect(xs).toEqual([...new Set(xs)].sort((a, b) => a - b));
  }
  await expect(nav.locator(".navc-row", { hasText: chain[2]! })).toHaveAttribute("aria-label", /第 3 層 Thread/);
  await done();
});

test("左側清單：滑鼠移到主對話的頭像時變成展開、收合 Thread 的開關，點了不開啟對話；鍵盤也能切換", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const done = await guard(page);
  await page.request.get("/__e2e/coordinator");
  await login(page);
  const nav = page.getByRole("navigation", { name: "主要" });
  const thread = nav.locator(".navc-row", { hasText: "補 API 文件的範例" });
  const toggle = nav.getByRole("button", { name: "Thread：整理 API 文件" });
  const face = toggle.locator(".navc-fold-i");
  const url = page.url();
  // 預設收合：頭像角落標出底下有 Thread
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(thread).toHaveCount(0);
  expect((await face.boundingBox())!.width).toBeLessThan(20);
  await toggle.hover();
  expect((await face.boundingBox())!.width).toBeGreaterThan(24);
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await expect(thread).toBeVisible();
  expect(page.url()).toBe(url);
  // 滑鼠移到那列的其他地方：頭像照常顯示
  await nav.locator(".navc-row", { hasText: "整理 API 文件" }).locator(".navc-row-t").hover();
  await toggle.blur();
  await expect(face).toBeHidden();
  await toggle.press("Enter");
  await expect(thread).toHaveCount(0);
  // 沒有 Thread 的對話沒有開關；開啟 Thread 時所在的那組自動展開
  await expect(nav.getByRole("button", { name: /Thread：一般對話/ })).toHaveCount(0);
  await toggle.press("Enter");
  await thread.click();
  await page.reload();
  await expect(thread).toHaveAttribute("aria-current", "page");
  await done();
});

test("文字中提到的 Thread 顯示為標籤，點了在右分割開啟；指令的一部分照原文", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const done = await guard(page);
  await page.request.get("/__e2e/coordinator?mention=1");
  await login(page);
  await page.goto(`/#/chats/${LEAD}`);
  await expect(page.locator(".ch-bubble .ch-mention").last()).toHaveText("修登入 30 分鐘就逾時");
  const reply = page.locator(".ch-text").last();
  await expect(reply.locator(".ch-mention")).toHaveText(["在報表頁加上匯出 CSV", "修登入 30 分鐘就逾時", "審 MR !42，重點看權限檢查"]);
  await expect(reply.locator("code")).toHaveText("uran chat 00000000-0000-4000-8000-000000000004");
  await reply.locator(".ch-mention").nth(2).click();
  await expect(page).toHaveURL(new RegExp(`#/chats/${LEAD}\\?side=00000000-0000-4000-8000-000000000004$`));
  await expect(page.locator("#ch-side h2")).toContainText("審 MR !42");
  await done();
});

test("並排的主對話與 Thread 是同一個 Agent：待核准各顯示各的，不重複", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const { same } = await nested(page);
  await login(page);
  await page.goto(`/#/chats/${LEAD}`);
  await expect(page.locator(".ch-appr")).toContainText("2 筆等你核准");
  await page.goto(`/#/chats/${LEAD}?side=${same}`);
  const main = page.getByRole("region", { name: "對話", exact: true }).locator(".ch-appr");
  const side = page.locator("#ch-side .ch-appr");
  await expect(main).toContainText("1 筆等你核准");
  await expect(main).toContainText("left-pad");
  await expect(side).toContainText("1 筆等你核准");
  await expect(side).toContainText("csv-writer");
});

test("停止回合：有排入的訊息時先列出會清除幾則，停止後標示「已由你停止」；Thread 的任務維持進行中", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/chats/new?agent=main");
  await page.getByRole("textbox", { name: "第一句" }).fill("暖身");
  await page.getByRole("textbox", { name: "第一句" }).press("Enter");
  await expect(page.getByRole("region", { name: "權限詢問" }).getByRole("button", { name: "允許", exact: true })).toBeVisible();
  const next = page.getByRole("textbox", { name: "下一句" });
  await next.fill("第一則");
  await next.press("Enter");
  await expect(page.locator(".ch-queued")).toHaveCount(1);
  await page.getByRole("button", { name: "停止", exact: true }).click();
  const dlg = page.getByRole("dialog", { name: "停止回合" });
  await expect(dlg.locator(".risk-facts")).toContainText("1 則一併清除，不會送出");
  await expect(dlg.locator(".risk-facts")).not.toContainText("任務");
  await dlg.getByRole("button", { name: "停止" }).click();
  await expect(page.locator(".ch-end")).toHaveText("已由你停止");
  await expect(page.locator(".ch-queued")).toHaveCount(0);
  await expect(page.locator(".ch-ended")).toContainText("等你的下一句");
  await expect(page.locator(".ch-ended")).not.toContainText("回合結束");

  await page.request.get("/__e2e/coordinator");
  await page.request.get("/__e2e/thread-tasks");
  const { same } = (await (await page.request.get("/__e2e/nested")).json()) as { same: string };
  await page.goto(`/#/chats/${same}`);
  await page.getByRole("button", { name: "停止", exact: true }).click();
  await expect(dlg.locator(".risk-facts")).toContainText("#50 維持進行中");
  await expect(dlg.locator(".risk-facts")).not.toContainText("失敗");
  await dlg.getByRole("button", { name: "取消" }).click();
  // 封存待審查的 Thread：任務一併結束
  await page.goto("/#/chats/00000000-0000-4000-8000-000000000004");
  await page.getByRole("button", { name: "對話操作" }).click();
  await page.getByRole("menuitem", { name: "封存" }).click();
  await expect(page.getByRole("dialog", { name: "封存對話" }).locator(".risk-facts")).toContainText("#41 還沒結束時一併標為完成");
  await done();
});

test("主對話代核准：通知與卡片倒數、可取消；已處理的寫出由誰決定", async ({ page }) => {
  const done = await guard(page);
  await nested(page);
  await page.request.get("/__e2e/notices?parent=51");
  await login(page);
  await page.goto("/#/approvals?show=all");
  const card = page.locator('.ap-card[data-row="51"]');
  await expect(card.locator(".ap-sched")).toContainText(/主對話已核准，\d+ 秒後生效/);
  await expect(page.locator('.ap-card[data-row="50"] .ap-sched')).toHaveCount(0);
  const notice = page.getByRole("region", { name: "通知" }).locator(".ap-line");
  await expect(notice).toContainText("主對話 lead 核准 #51 (套件申請)：npm left-pad 1.3.0");
  const left = async () => Number(/(\d+) 秒/.exec((await notice.textContent())!)![1]);
  const before = await left();
  expect(before).toBeLessThanOrEqual(30);
  await expect.poll(left).toBeLessThan(before);
  await card.getByRole("button", { name: "取消" }).click();
  await expect(card).toHaveCount(0);
  await expect(notice.getByRole("button", { name: "取消" })).toHaveCount(0);
  await page.goto("/#/approvals?status=done");
  await expect(page.locator(".ap-line").first()).toContainText("由你決定");
  await done();
});

test("要注意的通知列在待辦的通知，看過後頂列不再計入", async ({ page }) => {
  await login(page);
  await page.request.get(`/__e2e/notices?kind=secret_pushed&text=${encodeURIComponent("dev push x to group/app pushed, 1 place(s): .env:1: secret db")}`);
  await page.reload();
  const inbox = page.getByRole("banner").getByRole("link", { name: /^待辦/ });
  const notices = async () => Number(/通知 (\d+)/.exec((await inbox.getAttribute("aria-label")) ?? "")?.[1] ?? 0);
  await expect.poll(notices).toBeGreaterThan(0);
  const before = await notices();
  await inbox.click();
  await page.getByRole("button", { name: /^通知/ }).click();
  await expect(page.getByRole("region", { name: "最近的通知" })).toContainText("秘密已推送 (要換掉)");
  await expect.poll(notices).toBe(before - 1);
});

test("審查回覆改過內容：按上一頁先確認，留下時內容還在", async ({ page }) => {
  await page.request.get("/__e2e/approvals?reply=1");
  await login(page);
  await page.goto("/#/tasks");
  await page.goto("/#/approvals");
  await page.getByRole("button", { name: "審查並核准" }).click();
  const dlg = page.getByRole("dialog", { name: "審查回覆" });
  await dlg.getByRole("button", { name: "編輯", exact: true }).click();
  await dlg.getByRole("textbox", { name: "回覆內容" }).fill("改過的回覆");
  await page.goBack();
  const ask = page.getByRole("dialog").filter({ hasText: "未儲存" });
  await expect(ask).toBeVisible();
  await ask.getByRole("button", { name: /留在|取消/ }).click();
  await expect(page).toHaveURL(/#\/approvals/);
  await expect(dlg.getByRole("textbox", { name: "回覆內容" })).toHaveValue("改過的回覆");
});

test("主對話決定中的核准與權限詢問：不計數、不列在待辦與總覽、清單不標「等你」；Thread 說明在等什麼，仍可自己決定；主對話不決定後照常列出", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const done = await guard(page);
  await page.request.get("/__e2e/coordinator?held=1");
  await login(page);
  const thread = "00000000-0000-4000-8000-000000000002";
  await page.goto(`/#/chats/${thread}`);
  const held = page.getByRole("group", { name: "主對話決定中的核准" });
  await expect(held).toContainText("主對話決定中，你也可以先決定");
  const permits = page.getByRole("group", { name: "主對話決定中的權限詢問" });
  await expect(permits.getByRole("button", { name: "允許", exact: true })).toBeEnabled();
  await expect(page.getByText("筆等你核准")).toHaveCount(0);
  await expect(page.locator(".navc-wait")).toHaveCount(0);
  await expect(page).not.toHaveTitle(/^\(/);
  // 待辦頁不列；由 Thread 開啟的那一筆可以決定
  await page.goto("/#/approvals");
  await expect(page.getByRole("region", { name: "審核", exact: true })).toBeVisible();
  await expect(page.locator(".ap-card")).toHaveCount(0);
  await page.goto("/#/overview");
  await expect(page.locator(".ov-sum").getByText("待核准")).toHaveText("待核准 0");
  await page.goto(`/#/chats/${thread}`);
  await held.getByRole("link", { name: "自己決定" }).click();
  await expect(page.locator(".ap-card")).toHaveCount(1);
  await expect(page.locator(".ap-card")).toContainText("主對話決定中，你也可以先決定");
  await page.locator(".ap-card").getByRole("button", { name: "看全文後核准" }).click();
  await page.getByRole("dialog", { name: "看全文後核准" }).getByRole("button", { name: "核准", exact: true }).click();
  await expect(page.locator(".ap-card")).toHaveCount(0);
  // 主對話沒有決定：照常列出
  await page.request.get("/__e2e/coordinator?held=0");
  await page.goto(`/#/chats/${thread}`);
  await expect(page.getByText("1 筆等你核准")).toBeVisible();
  await expect(page.getByRole("group", { name: "等你回答的權限詢問" })).toBeVisible();
  await expect(held).toHaveCount(0);
  await expect(page.locator(".navc-wait").first()).toBeVisible();
  await done();
});
