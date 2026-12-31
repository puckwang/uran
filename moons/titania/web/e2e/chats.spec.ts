// 對話頁 (docs/web/chats.md) 的 E2E：新對話 → 即時看到輸出 → 回答權限詢問 → 送出下一句、封存的分群、任務的立即開始。
// 假伺服器 (e2e/server.mjs) 以計時器模擬回合，只模仿前端需要的部分。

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

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("對話：新對話與進行中的對話都能改模型與思考深度，改的只有那一項", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/chats/new");
  const pane = page.getByRole("region", { name: "新對話" });
  const pick = async (scope: typeof pane, name: string) => {
    await scope.getByRole("button", { name: /^模型與思考深度/ }).click();
    await scope.getByRole("menuitemradio", { name, exact: true }).click();
  };
  await pick(pane, "sonnet");
  await expect(pane.locator(".cmp-model")).toHaveText("sonnet");
  await expect(pane.locator(".cmp-model")).toBeFocused();
  await pick(pane, "low");
  await expect(pane.locator(".cmp-model")).toHaveText("sonnet · low");
  const started = page.waitForRequest("**/api/chats/start");
  await pane.getByRole("textbox", { name: "第一句" }).fill("加上匯出 CSV");
  await pane.getByRole("button", { name: "送出" }).click();
  expect((await started).postDataJSON()).toMatchObject({ agent: "main", text: "加上匯出 CSV", model: "sonnet", effort: "low" });

  // 回合進行中也能改；選單標出目前的
  const main = page.getByRole("region", { name: "對話", exact: true }).last();
  await expect(main.locator(".cmp-model")).toHaveText("sonnet · low");
  await main.getByRole("button", { name: /^模型與思考深度/ }).click();
  await expect(main.locator('.cmp-model-g [aria-checked="true"]')).toHaveText(["sonnet", "low"]);
  await page.keyboard.press("Escape");
  const changed = page.waitForRequest("**/api/chats/model");
  await pick(main, "opus");
  expect(Object.keys((await changed).postDataJSON()).sort()).toEqual(["id", "model"]);
  await expect(main.locator(".cmp-model")).toHaveText("opus · low");
  // 還沒存好就送出：等存好才送，不會被擋下
  await page.request.get("/__e2e/delay?method=POST&path=/api/chats/model&ms=600");
  const order: string[] = [];
  page.on("request", (r) => r.method() === "POST" && /chats\/(model|send)$/.test(r.url()) && order.push(r.url().split("/").pop()!));
  await pick(main, "haiku");
  await main.getByRole("textbox", { name: "下一句" }).fill("再加上 JSON");
  await main.getByRole("button", { name: "送出" }).click();
  await expect(main.locator(".ch-queued")).toContainText("再加上 JSON");
  // 訊息先顯示，等模型存好才送
  await expect.poll(() => order).toEqual(["model", "send"]);
  await pick(main, "opus");
  // 改回 Agent 的設定；重新載入後還在
  await main.getByRole("button", { name: /^模型與思考深度/ }).click();
  await main.getByRole("group", { name: "思考深度" }).getByRole("menuitemradio", { name: "Agent 的設定" }).click();
  await expect(main.locator(".cmp-model")).toHaveText("opus");
  await page.reload();
  await expect(main.locator(".cmp-model")).toHaveText("opus");
  // 窄螢幕：選單不超出畫面
  await page.setViewportSize({ width: 360, height: 640 });
  await main.getByRole("button", { name: /^模型與思考深度/ }).click();
  const box = await main.locator(".cmp-tools .menu").boundingBox();
  expect(box!.x).toBeGreaterThanOrEqual(0);
  expect(box!.y).toBeGreaterThanOrEqual(0);
  expect(box!.x + box!.width).toBeLessThanOrEqual(360);
  expect(box!.y + box!.height).toBeLessThanOrEqual(640);
  // 新對話的輸入框在畫面中間：選單往下開，不被標題列蓋住
  await page.goto("/#/chats/new");
  await pane.getByRole("button", { name: /^模型與思考深度/ }).click();
  await expect(pane.getByRole("menuitemradio", { name: "max" })).toBeInViewport();
  const head = await pane.locator(".ch-head").boundingBox();
  expect((await pane.locator(".cmp-tools .menu").boundingBox())!.y).toBeGreaterThanOrEqual(head!.y + head!.height);
  await done();
});

test("對話：新對話 → 即時輸出 → 允許權限詢問 → 回合結束後送出下一句 → 封存與取消封存", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  // 沒有對話：導覽的清單與全部對話頁都顯示「沒有對話」
  const nav = page.getByRole("navigation", { name: "主要" });
  await expect(nav.locator(".navc-empty")).toHaveText("沒有對話");
  await nav.getByRole("link", { name: "全部對話" }).click();
  await expect(page.locator("main h1")).toHaveText("全部對話");
  await expect(page.locator("main .empty")).toHaveText("沒有對話");
  await nav.getByRole("link", { name: "新增對話" }).click();
  // 新對話不是對話框：右側直接輸入第一句 (同 Claude 網頁版)；不再列出 Agent 在哪裡執行的說明
  await expect(page).toHaveURL(/#\/chats\/new$/);
  const pane = page.getByRole("region", { name: "新對話" });
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(pane.locator(".ch-hello")).toHaveText("M要 main 做什麼？");
  await expect(pane.getByRole("combobox", { name: "Agent" })).toContainText("main");
  // Agent 選單旁標出開著的模式 (main 開著指揮)
  await expect(pane.getByLabel("main 開著的模式")).toHaveText("指揮");
  // 還沒有回合：顯示 Agent 設定的模型 (main 沒有設定 model，為預設模型)；不顯示 permission mode
  await expect(pane.locator(".cmp-model")).toHaveText("預設模型");
  const first = pane.getByRole("textbox", { name: "第一句" });
  await expect(first).toBeFocused();
  // 空白不能送出 (Enter 也一樣)
  await expect(pane.getByRole("button", { name: "送出" })).toBeDisabled();
  await first.press("Enter");
  await first.fill("  \n ");
  await first.press("Enter");
  await expect(pane.getByRole("alert")).toHaveCount(0);
  await expect(page).toHaveURL(/#\/chats\/new$/);
  await first.fill("");
  // 指定的 Agent 不存在：不改選別的 Agent，不能送出
  await page.goto("/#/chats/new?agent=ghost");
  const ghost = page.getByRole("region", { name: "新對話" });
  await expect(ghost.locator(".ch-hello")).toHaveText("找不到 Agent ghost");
  await expect(ghost.getByRole("textbox", { name: "第一句" })).toBeDisabled();
  await expect(ghost.getByRole("combobox", { name: "Agent" })).toContainText("選擇 Agent");
  await expect(page).toHaveURL(/agent=ghost$/);
  await nav.getByRole("link", { name: "新增對話" }).click();
  await expect(page).toHaveURL(/#\/chats\/new$/);
  // Shift+Enter 換行，Enter 送出
  await first.fill("在 team/app");
  await first.press("Shift+Enter");
  await first.pressSequentially("加上匯出 CSV");
  await expect(first).toHaveValue("在 team/app\n加上匯出 CSV");
  await first.fill("在 team/app 加上匯出 CSV");
  await first.press("Enter");
  // 執行中：在所有訊息的最下面，與訊息同一欄 (回合很快就到權限詢問，一次取位置)
  const geo = await page.waitForFunction(() => {
    const run = document.querySelector(".ch-run")?.getBoundingClientRect();
    const list = document.querySelector(".ch-items")?.getBoundingClientRect();
    return run && list ? { dx: Math.abs(run.left - list.left), below: run.top >= list.bottom } : null;
  });
  expect(await geo.jsonValue()).toEqual({ dx: 0, below: true });
  await expect(page).toHaveURL(/#\/chats\/[0-9a-f-]{36}$/);

  const main = page.getByRole("region", { name: "對話", exact: true }).last();
  await expect(main.locator(".ch-bubble")).toHaveText("在 team/app 加上匯出 CSV");
  // 導覽的對話清單：新的對話在最上面，標示為目前的對話
  await expect(nav.locator(".navc-row").first()).toHaveAttribute("aria-current", "page");
  // 是哪個 Agent：回覆的開頭與輸入框有頭像與名稱 (標題列只留狀態，Agent 收在「⋯」)
  await expect(main.locator(".ch-head .ch-agent")).toHaveCount(0);
  await expect(main.locator(".ch-who").first()).toHaveText("Mmain");
  await expect(main.locator(".ch-send .cmp-tools .av-name")).toHaveText("Mmain");
  // Agent 的文字 (markdown)；tool 呼叫預設隱藏 (折成一列)，執行中的另外顯示
  await expect(main.locator(".ch-text strong")).toHaveText("匯出");
  await expect(main.locator("li.ch-i-tool")).toHaveCount(0);
  await expect(main.locator("details.ch-quiet > summary").first()).toContainText("tool 呼叫");
  // 「⋯」→ 顯示所有 tool 呼叫 (記住選擇)
  await main.getByRole("button", { name: "對話操作" }).click();
  await page.getByRole("menuitemcheckbox", { name: "顯示所有 tool 呼叫" }).click();
  await page.keyboard.press("Escape");
  const read = main.locator("li.ch-i-tool details.ch-tool").first();
  await expect(read.locator("summary")).toContainText("Read");
  await expect(read.locator("summary")).toContainText("src/pages/Report.tsx");
  await expect(read.locator("pre").first()).toBeHidden();
  await read.locator("summary").click();
  await expect(read.locator("pre").last()).toContainText("return null;");

  // 權限詢問：tool、輸入、剩餘時間；回合進行中仍可輸入 (Agent 做完這一步就收到)
  const card = main.getByRole("region", { name: "權限詢問" });
  await expect(card).toContainText("Bash");
  // Bash 分段顯示指令；完整輸入收在 details 內
  await expect(card.locator(".ch-permit-sec").first()).toContainText("指令");
  await expect(card.locator(".ch-permit-sec pre").first()).toHaveText("npm test -- csv");
  await expect(card.locator(".ch-permit-raw pre")).toBeHidden();
  await card.locator(".ch-permit-raw summary").click();
  await expect(card.locator(".ch-permit-raw pre")).toContainText('"command": "npm test -- csv"');
  await expect(card.locator(".ch-left")).toHaveText(/^剩 (10:00|9:\d\d)$/);
  await expect(page.getByRole("textbox", { name: "下一句" })).toBeEnabled();
  await expect(page.getByRole("textbox", { name: "下一句" })).toHaveAttribute("placeholder", /做完這一步就會收到/);
  await expect(main.getByRole("button", { name: "停止" })).toBeVisible();
  // 導覽：等你回答的數字與清單上的點
  // 左側不顯示「N 個詢問等你回答」，只在對話列以「等你」標籤標示；頭像外框為等你 (琥珀)
  await expect(nav.getByText(/詢問等你/)).toHaveCount(0);
  await expect(nav.locator(".navc-row .navc-wait")).toHaveText("等你");
  await expect(nav.locator(".navc-row .av-ring")).toHaveClass(/av-ring-wait/);
  await card.getByRole("button", { name: "允許" }).click();
  await expect(card.locator(".ch-permit-r")).toContainText("已允許");
  await expect(main.locator(".ch-text").last()).toHaveText("測試通過。");
  // 正常的回合結束不顯示
  await expect(main.locator(".ch-end")).toHaveCount(0);
  await expect(nav.locator(".navc-row .navc-dot")).toHaveCount(0);

  // 下一句
  const box = page.getByRole("textbox", { name: "下一句" });
  await expect(box).toBeEnabled();
  await expect(box).toHaveAttribute("placeholder", "回覆 main");
  await box.fill("檔名加上日期");
  await box.press("Enter");
  await expect(box).toHaveValue("");
  await expect(main.locator(".ch-bubble")).toHaveText(["在 team/app 加上匯出 CSV", "檔名加上日期"]);
  await expect(main.locator(".ch-text").last()).toHaveText("已處理：檔名加上日期");

  // 封存：確認後只能看；取消封存後可以再送出
  // 封存與取消封存收在「⋯」選單 (停止留在外面)
  await expect(main.getByRole("button", { name: "封存", exact: true })).toHaveCount(0);
  await main.getByRole("button", { name: "對話操作" }).click();
  await page.getByRole("menuitem", { name: "封存", exact: true }).click();
  await page.getByRole("dialog", { name: "封存對話" }).getByRole("button", { name: "封存" }).click();
  // 封存後輸入框的位置改為取消封存
  await expect(box).toHaveCount(0);
  await expect(main.getByText("對話已封存")).toBeVisible();
  await expect(main.getByRole("button", { name: "取消封存" })).toBeVisible();
  // 開著時左側仍列出；離開後只在全部對話頁的「已封存」(預設收起)
  await expect(nav.locator(".navc-row")).toHaveCount(1);
  const url = page.url();
  await nav.getByRole("link", { name: "全部對話" }).click();
  await expect(page.locator(".ch-row")).toHaveCount(0);
  await expect(nav.locator(".navc-row")).toHaveCount(0);
  await page.locator("main").getByRole("button", { name: /已封存/ }).click();
  await expect(page.locator(".ch-row")).toHaveCount(1);
  await expect(page.locator(".ch-row .av-ring")).toHaveClass(/off/);
  await page.goto(url);
  await main.getByRole("button", { name: "對話操作" }).click();
  await expect(page.getByRole("menuitem", { name: "封存", exact: true })).toHaveCount(0);
  await page.getByRole("menuitem", { name: "取消封存" }).click();
  await expect(box).toBeEnabled();
  await main.getByRole("button", { name: "對話操作" }).click();
  await expect(page.getByRole("menuitem", { name: "封存", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  await done();
});

test("對話：拒絕權限詢問 (失敗的回合結束仍顯示)；沒有變更分頁", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/agents/main");
  await page.getByRole("button", { name: "新對話" }).click();
  // Agent 頁的新對話：預先選好這個 Agent
  await expect(page).toHaveURL(/#\/chats\/new\?agent=main$/);
  const pane = page.getByRole("region", { name: "新對話" });
  await expect(pane.getByRole("combobox", { name: "Agent" })).toContainText("main");
  await pane.getByRole("textbox", { name: "第一句" }).fill("試試看");
  await pane.getByRole("button", { name: "送出" }).click();
  await expect(page).toHaveURL(/#\/chats\/[0-9a-f-]{36}$/);
  const main = page.getByRole("region", { name: "對話", exact: true }).last();
  const card = main.getByRole("region", { name: "權限詢問" });
  await card.getByRole("button", { name: "拒絕" }).click();
  await expect(card.locator(".ch-permit-r")).toContainText("已拒絕");
  await expect(main.locator(".ch-end")).toContainText("回合失敗");
  await expect(main.locator(".ch-end pre")).toHaveText("the user denied this tool call");

  // 對話頁不再有「變更」分頁
  await expect(page.getByRole("tab", { name: "變更" })).toHaveCount(0);

  // 失敗後仍可送出下一句
  await page.getByRole("textbox", { name: "下一句" }).fill("再試一次");
  await page.getByRole("button", { name: "送出" }).click();
  await expect(main.locator(".ch-text").last()).toHaveText("已處理：再試一次");
  await done();
});

test("停止回合；任務：立即開始 (選 Agent，或接續 idle 的對話)，之後可繼續對話", async ({ page, request }) => {
  await request.get("/__e2e/queue?agents=main");
  const done = await guard(page);
  await login(page);
  // 先有一段 main 的 idle 對話 (權限詢問時停止回合)
  await page.goto("/#/chats/new");
  await page.getByRole("textbox", { name: "第一句" }).fill("暖身");
  await page.getByRole("textbox", { name: "第一句" }).press("Enter");
  const main = page.getByRole("region", { name: "對話", exact: true }).last();
  await expect(main.getByRole("region", { name: "權限詢問" }).getByRole("button", { name: "允許" })).toBeVisible();
  await main.getByRole("button", { name: "停止" }).click();
  await expect(main.getByRole("region", { name: "權限詢問" }).locator(".ch-permit-r")).toContainText("已拒絕");
  await expect(page.getByRole("textbox", { name: "下一句" })).toHaveAttribute("placeholder", /^回覆 /);
  await expect(main.locator(".ch-end")).toHaveText("已由你停止");
  await expect(page.getByRole("textbox", { name: "下一句" })).toBeEnabled();

  await page.goto("/#/tasks?id=18");
  const blade = page.getByRole("complementary", { name: "詳細" });
  await blade.getByRole("button", { name: "立即開始" }).click();
  const dlg = page.getByRole("dialog", { name: "立即開始 #18" });
  await dlg.getByRole("combobox", { name: "Agent", exact: true }).click();
  await page.getByRole("option", { name: "main", exact: true }).click();
  await expect(dlg.getByRole("radio", { name: "開一段新對話" })).toBeChecked();
  await dlg.getByRole("radio", { name: "接續「暖身」" }).check();
  await expect(dlg.locator(".risk-facts")).toHaveCount(0);
  await dlg.getByRole("button", { name: "開始" }).click();
  await expect(page).toHaveURL(/#\/chats\/[0-9a-f-]{36}$/);
  await expect(main.locator(".ch-bubble").last()).toHaveText("任務 #18：整理 roadmap");
  await expect(main.getByRole("link", { name: "任務 #18" })).toBeVisible();

  await page.goto("/#/tasks?id=18");
  await expect(blade.getByRole("button", { name: "立即開始" })).toHaveCount(0);
  await blade.getByRole("link", { name: "繼續對話" }).click();
  await expect(page).toHaveURL(/#\/chats\/[0-9a-f-]{36}$/);
  await done();
});

test("Thread 的右分割：拖拉與用鍵盤調整寬度、重新整理後保留；對話內容的寬度；窄螢幕開成整頁", async ({ page, request }) => {
  await page.setViewportSize({ width: 1400, height: 900 });
  const check = await guard(page);
  await request.get("/__e2e/coordinator");
  await login(page);
  const main = "00000000-0000-4000-8000-000000000001";
  const thread = "00000000-0000-4000-8000-000000000004";
  await page.goto(`/#/chats/${main}?side=${thread}`);
  const side = page.getByRole("region", { name: "Thread" });
  const sep = page.getByRole("separator", { name: "側欄的寬度" });
  await expect(side).toBeVisible();
  const width = async () => Math.round((await page.locator("#ch-side").boundingBox())!.width);
  expect(await width()).toBe(480);

  // 鍵盤：← 兩次變寬 32、Home 最窄、End 最寬
  await sep.focus();
  await page.keyboard.press("ArrowLeft");
  await page.keyboard.press("ArrowLeft");
  await expect(sep).toHaveAttribute("aria-valuenow", "512");
  expect(await width()).toBe(512);
  await page.keyboard.press("Home");
  expect(await width()).toBe(320);
  // 最寬：對話至少留 360px
  await page.keyboard.press("End");
  const wide = await width();
  expect(wide).toBeGreaterThan(600);
  expect(Math.round((await page.locator(".ch-main").first().boundingBox())!.width)).toBe(360);
  await expect(sep).toHaveAttribute("aria-valuemax", String(wide));
  await expect(sep).toHaveAttribute("aria-valuenow", String(wide));

  // 拖拉：往右拖變窄，超出範圍時停在下限
  const box = (await sep.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + 200);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width / 2 + (wide - 600), box.y + 200, { steps: 4 });
  await page.mouse.up();
  await expect(sep).toHaveAttribute("aria-valuenow", "600");
  const at = (await sep.boundingBox())!;
  await page.mouse.move(at.x + at.width / 2, at.y + 200);
  await page.mouse.down();
  await page.mouse.move(at.x + 1000, at.y + 200, { steps: 4 });
  await page.mouse.up();
  await expect(sep).toHaveAttribute("aria-valuenow", "320");
  // 雙擊回到預設；重新整理後保留
  await sep.dblclick();
  await expect(sep).toHaveAttribute("aria-valuenow", "480");
  await sep.focus();
  await page.keyboard.press("ArrowRight");
  await page.reload();
  await expect(sep).toHaveAttribute("aria-valuenow", "464");
  expect(await width()).toBe(464);

  // 回到清單：回到 Thread 面板 (同一段主對話)
  await side.getByRole("link", { name: "全部 Thread" }).click();
  await expect(page).toHaveURL(new RegExp(`${main}$`));
  await expect(page.getByRole("complementary", { name: "Thread" })).toBeVisible();

  // 對話內容的寬度：「⋯」選窄、全寬
  const pane = page.getByRole("region", { name: "對話", exact: true });
  const items = pane.locator(".ch-items");
  await pane.getByRole("button", { name: "對話操作" }).click();
  await page.getByRole("menuitemradio", { name: "窄" }).click();
  await page.keyboard.press("Escape");
  expect(await items.evaluate((e) => getComputedStyle(e).maxWidth)).toBe("640px");
  await pane.getByRole("button", { name: "對話操作" }).click();
  await page.getByRole("menuitemradio", { name: "全寬" }).click();
  await page.keyboard.press("Escape");
  expect(await items.evaluate((e) => getComputedStyle(e).maxWidth)).toBe("none");
  await page.reload();
  expect(await pane.locator(".ch-items").evaluate((e) => getComputedStyle(e).maxWidth)).toBe("none");

  // 窄螢幕：不分割，Thread 開成整頁
  await page.setViewportSize({ width: 700, height: 900 });
  await page.goto(`/#/chats/${main}?side=${thread}`);
  await expect(page).toHaveURL(new RegExp(`/chats/${thread}$`));
  await expect(sep).toHaveCount(0);
  await check();
});

test("主對話：Thread 縮排在底下、右側面板依狀態分組、Thread 標出主對話的指示", async ({ page, request }) => {
  const check = await guard(page);
  await request.get("/__e2e/coordinator");
  await login(page);
  const main = "00000000-0000-4000-8000-000000000001";
  await page.goto(`/#/chats/${main}`);
  const board = page.getByRole("complementary", { name: "Thread" });
  await expect(board).toBeVisible();
  // 待審查的 Thread 與回報
  await expect(board.getByText("審 MR !42，重點看權限檢查")).toBeVisible();
  // 主對話的喚醒回合：Thread 的回報卡片，有頭像、標題與狀態 (不顯示 id 與給 agent 的原文)；點標題在側欄打開
  const wakes = page.locator(".ch-notice .rp");
  await expect(wakes.locator(".rp-t")).toHaveText(["審 MR !42，重點看權限檢查", "修登入 30 分鐘就逾時", "在報表頁加上匯出 CSV"]);
  for (const [i, state] of ["待審查", "失敗", "等你回答"].entries()) await expect(wakes.nth(i).locator(".rp-h")).toContainText(state);
  expect(await page.locator(".ch-notice").allTextContents()).not.toContainEqual(expect.stringContaining("thread:"));
  // Thread 的回覆在卡片裡：短的直接顯示，長的先收合，只列第一句
  const replies = page.locator(".rp-b");
  await expect(replies).toHaveCount(2);
  await expect(replies.first()).toContainText("分頁參數沒有上限");
  await expect(replies.first().locator("strong")).toHaveText("2 個問題");
  expect(await replies.first().locator("p").first().evaluate((e) => getComputedStyle(e).textAlign)).not.toBe("center");
  const long = wakes.nth(1);
  await expect(long.getByText("第 20 行：auth 測試的輸出")).toHaveCount(0);
  expect(await long.locator(".rp-first p").evaluate((e) => getComputedStyle(e).textAlign)).not.toBe("center");
  // 收合的那一行再長也不超出對話
  const [line, room] = await long.locator(".rp-first p").evaluate((e) => {
    e.textContent = "很長的一行".repeat(80);
    return [e.getBoundingClientRect().width, e.closest(".ch-items")!.getBoundingClientRect().width] as const;
  });
  expect(line).toBeLessThanOrEqual(room);
  await long.getByRole("button", { name: "展開回報" }).click();
  await expect(long.getByText("第 20 行：auth 測試的輸出")).toBeVisible();
  await long.getByRole("button", { name: "收合回報" }).click();
  await expect(wakes.first().locator("a.rp-t")).toHaveAttribute("href", `#/chats/${main}?side=00000000-0000-4000-8000-000000000004`);
  // Thread 的計畫 (Task 工具)：卡片顯示完成數，開啟後頂端有進度與進行中的項目，點開列出所有項目 (文字只當純文字)
  const login30 = board.locator(".co-card", { hasText: "修登入 30 分鐘就逾時" });
  await expect(login30.locator(".av-prog-fg")).toHaveAttribute("stroke-dasharray", "50 100");
  await expect(login30).toContainText("計畫 2/4");
  // 面板的卡片：只有進行中的那一項與「還有 n 項 · 展開」；展開列出所有項目
  const login30Li = board.locator(".co-li", { hasText: "修登入 30 分鐘就逾時" });
  await expect(login30Li.locator(".plan-s")).toHaveText(["進行中：修正並補測試 <img src=x onerror=alert(1)>"]);
  await login30Li.getByRole("button", { name: /^還有 1 項 · 展開計畫/ }).click();
  await expect(login30Li.locator(".plan-s")).toHaveCount(4);
  await expect(login30Li.locator(".plan-s.completed .plan-x").first()).toHaveCSS("text-decoration-line", "line-through");
  await login30Li.getByRole("button", { name: /^收起計畫/ }).click();
  await expect(login30Li.locator(".plan-s")).toHaveCount(1);
  await login30.click();
  const planned = page.getByRole("region", { name: "Thread" }).getByRole("region", { name: "計畫" });
  const planHead = planned.getByRole("button", { name: /計畫/ });
  await expect(planHead).toHaveAttribute("aria-expanded", "false");
  await expect(planned.locator(".plan-cur")).toHaveText("修正並補測試 <img src=x onerror=alert(1)>");
  await planHead.click();
  await expect(planned.locator(".plan-s")).toHaveText(["已完成：重現逾時", "已完成：找出 TTL 的單位錯誤", "進行中：修正並補測試 <img src=x onerror=alert(1)>", "未開始：開 MR"]);
  await expect(planned.locator("img")).toHaveCount(0);
  await expect(planned.locator(".plan-s.in_progress")).toHaveCount(1);
  await page.goto(`/#/chats/${main}`);
  // 點 Thread：在右分割開啟，標出主對話的指示
  await board.getByText("審 MR !42，重點看權限檢查").click();
  await expect(page).toHaveURL(new RegExp(`${main}\\?side=00000000-0000-4000-8000-000000000004$`));
  const side = page.getByRole("region", { name: "Thread" });
  await expect(side.locator(".ch-bubble.from-main").first()).toContainText("主對話");
  // 主對話傳來的以 Markdown 顯示，引用你的話維持原文；你自己打的不變
  await page.getByRole("link", { name: "全部 Thread" }).click();
  await board.getByText("在報表頁加上匯出 CSV").first().click();
  const said = side.locator(".ch-bubble.from-main").first();
  await expect(said.locator(".md strong")).toHaveText("檔名含日期");
  await expect(said.locator(".md code")).toHaveText("npm test");
  await expect(said.locator(".ch-quote")).toContainText("引用你說的話");
  await expect(said.locator(".ch-quote blockquote")).toHaveText("是同一台嗎？\n\n用 **A** 查");
  await expect(said).not.toContainText("copied by uran");
  await page.getByRole("link", { name: "全部 Thread" }).click();
  await board.getByText("審 MR !42，重點看權限檢查").click();
  // 開成整頁：有回主對話的連結
  await side.getByRole("button", { name: "對話操作" }).click();
  await page.getByRole("menuitem", { name: "開成整頁" }).click();
  await expect(page).toHaveURL(/-000000000004$/);
  await page.getByRole("link", { name: "主對話" }).first().click();
  await expect(page).toHaveURL(new RegExp(`${main}$`));
  // 主對話裡開出的 Thread 有連結；面板分組：等你回答與失敗在「等你處理」
  const cards = page.locator(".co-tc");
  await expect(cards).toHaveCount(3);
  // 執行中的 Thread 預設展開計畫 (勾選清單)，其他收起只顯示完成數
  const runCard = page.getByRole("group", { name: "Thread：修登入 30 分鐘就逾時" }).first();
  await expect(runCard.locator(".plan-s")).toHaveText(["已完成：重現逾時", "已完成：找出 TTL 的單位錯誤", "進行中：修正並補測試 <img src=x onerror=alert(1)>", "未開始：開 MR"]);
  await expect(runCard.locator("img")).toHaveCount(0);
  await expect(runCard.getByRole("button", { name: "計畫 2/4，收起" })).toHaveAttribute("aria-expanded", "true");
  await runCard.getByRole("button", { name: "計畫 2/4，收起" }).click();
  await expect(runCard.locator(".plan-s")).toHaveCount(0);
  await runCard.getByRole("button", { name: "計畫 2/4，展開" }).click();
  await expect(runCard.locator(".plan-s")).toHaveCount(4);
  // Thread 操作與回合結束折疊：展開後才看得到
  const quiet = page.locator("details.ch-quiet").filter({ hasText: "Thread 操作" }).first();
  await expect(quiet.getByText("mcp__uran__read_thread")).toBeHidden();
  await quiet.locator(":scope > summary").click();
  await expect(quiet.getByText("mcp__uran__read_thread")).toBeVisible();
  // 面板只分處理中與已封存 (收合)
  await expect(board.locator(".co-group-h")).toHaveText([/^處理中\d+$/, /^已封存\d+$/]);
  // 等你回答的排最前，有文字標示
  await expect(board.locator(".co-card").first().locator(".tag")).toHaveText("等你");
  await expect(board.locator(".co-card").first().locator(".sr-only")).toContainText("等你回答");
  // 卡片的「⋯」：封存回合已結束的 Thread (先確認)
  const changelog = board.locator(".co-li", { hasText: "更新 v0.3 的 CHANGELOG" });
  const activeN = Number((await board.locator(".co-group-h").first().locator(".co-n").textContent()) ?? "0");
  await changelog.hover();
  await changelog.getByRole("button", { name: /^Thread 操作/ }).click();
  await page.getByRole("menuitem", { name: "封存", exact: true }).click();
  await page.getByRole("dialog", { name: "封存 Thread" }).getByRole("button", { name: "封存" }).click();
  await expect(board.locator(".co-group-h").first().locator(".co-n")).toHaveText(String(activeN - 1));
  // 執行中的 Thread 不能封存
  const running = board.locator(".co-li", { hasText: "修登入 30 分鐘就逾時" });
  await running.hover();
  await running.getByRole("button", { name: /^Thread 操作/ }).click();
  await expect(page.getByRole("menuitem", { name: "封存", exact: true })).toHaveCount(0);
  await page.keyboard.press("Escape");
  // 收起側欄：按鈕上的點表示有 Thread 等你處理；重新整理後仍收起
  await page.getByRole("button", { name: "收起側欄" }).click();
  await expect(board).toHaveCount(0);
  const toggle = page.getByRole("button", { name: /^打開側欄：Thread \d+，有等你處理的$/ });
  await expect(toggle).toBeVisible();
  // 按鈕在標題列最右邊，「⋯」接在標題後面
  const head = page.locator(".ch-head").first();
  const tb = (await toggle.boundingBox())!;
  expect(tb.x).toBeGreaterThan((await head.locator(".ch-title").boundingBox())!.x + 200);
  expect(tb.x).toBeGreaterThan((await head.locator(".ch-menu").boundingBox())!.x);
  await page.reload();
  await expect(toggle).toBeVisible();
  await toggle.click();
  await expect(board).toBeVisible();
  await page.locator(".co-tc-a").first().click();
  await expect(page).toHaveURL(/\?side=00000000-0000-4000-8000-000000000002$/);
  await check();
});

test("對話頁按頂列的待辦：開在側欄的分頁，再按一次關閉；不離開對話", async ({ page, request }) => {
  await page.setViewportSize({ width: 1400, height: 900 });
  const check = await guard(page);
  await request.get("/__e2e/coordinator");
  // 其他測試可能已處理掉初始的待核准 (/__e2e/reset 不還原核准)
  await request.get("/__e2e/approvals?reset=1");
  await login(page);
  const main = "00000000-0000-4000-8000-000000000001";
  await page.goto(`/#/chats/${main}`);
  const btn = page.getByRole("banner").getByRole("link", { name: /^待辦/ });
  await expect(btn).toHaveAttribute("href", `#/chats/${main}?side=approvals`);
  // 有要審核的：頂列按鈕醒目；這段對話的 Agent 的核准卡片在對話最後，直接處理
  await expect(btn).toHaveClass(/\bhot\b/);
  const bar = page.locator(".ch-appr");
  await expect(bar).toContainText("1 筆等你核准");
  await expect(bar.getByRole("article", { name: "改 CI 的 push" }).getByRole("button", { name: "拒絕" })).toBeVisible();
  await btn.click();
  await expect(page).toHaveURL(new RegExp(`#/chats/${main}\\?side=approvals$`));
  const side = page.locator("#ch-side").getByRole("tab", { name: "待辦" });
  await expect(side).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("tabpanel", { name: "待辦" })).toContainText("審核");
  await expect(page.getByRole("region", { name: "對話" })).toBeVisible();
  await page.screenshot({ path: "/tmp/side-approvals.png" });
  await expect(btn).toHaveAttribute("href", `#/chats/${main}`);
  await btn.click();
  await expect(side).toHaveCount(0);
  // 其他頁面仍是待辦頁
  await page.goto("/#/tasks");
  await expect(btn).toHaveAttribute("href", "#/approvals");
  await check();
});

test("對話：Agent 的選擇題顯示成選項 (隱藏 tool 呼叫時也顯示)，單選點了即送出，複選勾選後送出；回答後不能再點", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/chats/new?agent=main");
  const pane = page.getByRole("region", { name: "新對話" });
  await pane.getByRole("textbox", { name: "第一句" }).fill("問我格式");
  await pane.getByRole("button", { name: "送出" }).click();
  await expect(page).toHaveURL(/#\/chats\/[0-9a-f-]{36}$/);
  const main = page.getByRole("region", { name: "對話", exact: true }).last();
  const q = main.getByRole("group", { name: "Agent 的問題" });
  await expect(q).toContainText("要用哪種格式？");
  await expect(q).toContainText("Excel 可直接開");
  // 標了 (Recommended) 的選項：標記改成標籤，送出的文字不含標記
  await expect(q.getByRole("button", { name: /^CSV推薦/ })).toBeVisible();
  await expect(q).not.toContainText("Recommended");
  await q.getByRole("button", { name: "CSV" }).click();
  await expect(main.locator(".ch-bubble").last()).toHaveText("要用哪種格式？：CSV");
  await expect(main.locator(".ch-text").last()).toHaveText("已處理：要用哪種格式？：CSV");
  // 回答過的題目：收成一行，展開只能看
  await expect(q.locator("summary")).toHaveText("問題：要用哪種格式？");
  await expect(q.locator(".ch-opt").first()).toBeHidden();
  await q.locator("summary").click();
  await expect(q.locator(".ch-opt").first()).toContainText("CSV");
  await expect(q.getByRole("button")).toHaveCount(0);

  // 多題：一次一題，單選點了到下一題；都答了才能送出
  await page.getByRole("textbox", { name: "下一句" }).fill("問我複選");
  await page.getByRole("button", { name: "送出" }).click();
  const q2 = main.getByRole("group", { name: "Agent 的問題" }).last();
  const send = q2.getByRole("button", { name: "送出回答" });
  await expect(q2).toContainText("1/2");
  await expect(send).toHaveCount(0);
  await q2.getByRole("button", { name: "JSON" }).click();
  await expect(q2).toContainText("2/2");
  await expect(q2.getByRole("group", { name: /要哪些欄位/ })).toBeFocused();
  await expect(send).toBeDisabled();
  await q2.getByRole("button", { name: "日期" }).click();
  await q2.getByRole("button", { name: "備註" }).click();
  await expect(q2.getByRole("button", { name: "日期" })).toHaveAttribute("aria-pressed", "true");
  // 往回看，選的還在
  await q2.getByRole("button", { name: "上一題" }).click();
  await expect(q2.getByRole("button", { name: "JSON" })).toHaveAttribute("aria-pressed", "true");
  await q2.getByRole("button", { name: "看下一題" }).click();
  await send.click();
  await expect(main.locator(".ch-bubble").last()).toHaveText("- 要用哪種格式？：JSON - 要哪些欄位？：日期、備註");
  await done();
});

test("多個視窗共用一條即時更新串流，leader 關閉時另一個接手；「⋯」可在新視窗開啟 Thread", async ({ page, context, request }) => {
  const check = await guard(page);
  await request.get("/__e2e/coordinator");
  await login(page);
  const main = "00000000-0000-4000-8000-000000000001";
  await page.goto(`/#/chats/${main}`);
  const board = page.getByRole("complementary", { name: "Thread" });
  await expect(board.getByText("審 MR !42，重點看權限檢查")).toBeVisible();
  const streams = async () => (await (await request.get("/__e2e/streams")).json()) as { open: number; count: number; last: string[] };
  await expect.poll(async () => (await streams()).open).toBe(1);
  // 卡片的「⋯」：在新視窗開啟 Thread；新視窗不另開串流，訂閱併入同一條
  const card = board.locator(".co-li", { hasText: "審 MR !42，重點看權限檢查" });
  await card.getByRole("button", { name: /Thread 操作/ }).click();
  const [popup] = await Promise.all([context.waitForEvent("page"), page.getByRole("menuitem", { name: "在新視窗開啟" }).click()]);
  await expect(popup).toHaveURL(/#\/chats\/00000000-0000-4000-8000-000000000004$/);
  await expect(popup.getByRole("button", { name: "對話操作" })).toBeVisible();
  await expect.poll(async () => (await streams()).last.some((t) => t.includes("000000000004"))).toBe(true);
  await expect.poll(async () => (await streams()).open).toBe(1);
  await check();
  // 原視窗 (leader) 關閉：新視窗接手重新連線，仍只有一條
  const before = (await streams()).count;
  await page.close();
  await expect.poll(async () => (await streams()).count).toBeGreaterThan(before);
  await expect.poll(async () => (await streams()).open).toBe(1);
  expect((await streams()).last.some((t) => t.includes("000000000004"))).toBe(true);
});

test("平行的權限詢問：一起列出、逐個回答、先回答還沒輪到的、全部允許", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  const start = async () => {
    await page.goto("/#/chats/new");
    await page.getByRole("textbox", { name: "第一句" }).fill("平行詢問");
    await page.getByRole("textbox", { name: "第一句" }).press("Enter");
  };
  await start();
  const main = page.getByRole("region", { name: "對話", exact: true }).last();
  const group = main.getByRole("group", { name: "等你回答的權限詢問" });
  const cards = group.locator(".ch-permit.ask");
  await expect(cards).toHaveCount(3);
  await expect(cards.locator(".ch-permit-sec pre")).toHaveText(["npm run lint", "npm run typecheck", "npm run build"]);
  // 還沒輪到的：標明可以先回答，沒有倒數
  await expect(cards.nth(2)).toContainText("接著要執行 Bash，可以先允許");
  await expect(cards.nth(2).getByRole("button", { name: "拒絕" })).toHaveCount(0);
  await expect(cards.locator(".ch-left")).toHaveCount(2);
  await expect(group.locator(".ch-permits-a")).toContainText("3 個等你回答 · 1 個還沒輪到，可以先允許");
  // 拒絕第二個：移回對話中並取得焦點，其他的仍在等
  await cards.nth(1).getByRole("button", { name: "拒絕" }).click();
  await expect(cards).toHaveCount(2);
  const denied = main.getByRole("region", { name: "權限詢問：已拒絕" });
  await expect(denied).toContainText("npm run typecheck");
  await expect(denied).toBeFocused();
  // 全部允許：逐個送出
  const sent: string[] = [];
  page.on("request", (r) => {
    if (r.url().endsWith("/api/chats/permit")) sent.push(r.postData() ?? "");
  });
  await group.getByRole("button", { name: "全部允許 (2)" }).click();
  await expect(group).toHaveCount(0);
  await expect(main.getByRole("region", { name: "權限詢問：已允許" })).toHaveCount(2);
  expect(sent.map((x) => (JSON.parse(x) as { allow: boolean }).allow)).toEqual([true, true]);
  await expect(main.locator(".ch-text").last()).toHaveText("測試通過。");
  await done();
});

test("平行的權限詢問：連按兩下「允許」不會允許移上來的下一個", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/chats/new");
  await page.getByRole("textbox", { name: "第一句" }).fill("平行詢問");
  await page.getByRole("textbox", { name: "第一句" }).press("Enter");
  const cards = page.getByRole("group", { name: "等你回答的權限詢問" }).locator(".ch-permit.ask");
  await expect(cards).toHaveCount(3);
  await cards.first().getByRole("button", { name: "允許" }).click();
  // 移上來的那一刻 (逐個畫面檢查) 按鈕是停用的，之後才能按
  const paused = await page.waitForFunction(() => {
    const c = document.querySelectorAll(".ch-permits .ch-permit.ask");
    return c.length === 2 ? { off: c[0]!.querySelector<HTMLButtonElement>(".ch-permit-a button")?.disabled } : null;
  });
  expect(await paused.jsonValue()).toEqual({ off: true });
  await expect(cards.first().getByRole("button", { name: "允許" })).toBeEnabled();
  await done();
});

test("分成好幾次呼叫的選擇題：合併成一張，一次答完再送出", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/chats/new");
  await page.getByRole("textbox", { name: "第一句" }).fill("問我 (複選、分開)");
  await page.getByRole("textbox", { name: "第一句" }).press("Enter");
  const main = page.getByRole("region", { name: "對話", exact: true }).last();
  const card = main.getByRole("group", { name: "Agent 的問題" });
  await expect(card).toHaveCount(1);
  await expect(card).toContainText("1/2");
  const send = card.getByRole("button", { name: "送出回答" });
  await card.getByRole("button", { name: "CSV" }).click();
  await expect(send).toBeDisabled();
  await card.getByRole("button", { name: "日期" }).click();
  await send.click();
  await expect(main.locator(".ch-bubble").last()).toContainText("- 要用哪種格式？：CSV\n- 要哪些欄位？：日期");
  // 回答後維持合併，收成一行
  await expect(card).toHaveCount(1);
  await expect(card.locator("summary")).toContainText("2 個問題");
  await done();
});

test("選擇題：略過一題或整張；連按兩下不會答到下一題", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/chats/new");
  await page.getByRole("textbox", { name: "第一句" }).fill("問我複選");
  await page.getByRole("textbox", { name: "第一句" }).press("Enter");
  const main = page.getByRole("region", { name: "對話", exact: true }).last();
  const card = main.getByRole("group", { name: "Agent 的問題" }).last();
  await card.getByRole("button", { name: "CSV" }).dblclick();
  await expect(card).toContainText("2/2");
  await expect(card.locator('[aria-pressed="true"]')).toHaveCount(0);
  await card.getByRole("button", { name: "略過" }).click();
  await card.getByRole("button", { name: "送出回答" }).click();
  await expect(main.locator(".ch-bubble").last()).toContainText("- 要用哪種格式？：CSV\n- 要哪些欄位？：略過 (不回答)");
  await expect(main.locator(".ch-text").last()).toContainText("已處理");
  // 收合後的長題目截短，不撐寬對話
  await card.locator(".ch-asked-t").evaluate((el) => (el.textContent = "很長的題目".repeat(60)));
  expect(await main.locator(".ch-body").evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
  // 只有一題：略過直接送出
  await page.getByRole("textbox", { name: "下一句" }).fill("問我格式");
  await page.getByRole("button", { name: "送出", exact: true }).click();
  await card.getByRole("button", { name: "略過" }).click();
  await expect(main.locator(".ch-bubble").last()).toHaveText("要用哪種格式？：略過 (不回答)");
  await done();
});

test("核准頁：一次核准這一頁的，高風險的不包含；取消不送出", async ({ page }) => {
  await page.request.get("/__e2e/approvals?add=1&many=3");
  const done = await guard(page);
  await login(page);
  await page.goto("/#/approvals");
  const sent: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "POST" && r.url().includes("/api/approvals/")) sent.push(new URL(r.url()).pathname);
  });
  await expect(page.locator(".ap-batch").getByRole("button", { name: "說明" })).toHaveAttribute("data-tip", /^不含高風險、回覆、要先看全文的/);
  await page.getByRole("button", { name: /^核准這 \d+ 筆$/ }).click();
  const box = page.getByRole("dialog", { name: "一次核准多筆" });
  await expect(box).toContainText("#102");
  // 不受信任來源的內容 (5)、改 CI 的 push (3) 是高風險，不在清單
  await expect(box).not.toContainText(/#[35] /);
  await page.keyboard.press("Escape");
  expect(sent).toEqual([]);
  await page.getByRole("button", { name: /^核准這 \d+ 筆$/ }).click();
  await box.getByRole("button", { name: /^核准 \d+ 筆$/ }).click();
  await expect(page.getByText(/^已核准 \d+ 筆$/).first()).toBeVisible();
  expect(sent.sort()).toEqual([100, 101, 102].map((n) => `/api/approvals/${n}/approve`));
  await expect(page.locator(".ap-card")).not.toHaveCount(0);
  await page.request.get("/__e2e/approvals?reset=1");
  await done();
});
