// 手機 (390px)：導覽抽屜、跳到主要內容、篩選收合、稽核的卡片與日期分組、設定的內層選單、核准按鈕、對話的清單與內容分開、
// 登入的倒數、複製指令。假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Page } from "@playwright/test";
import { settle, track } from "./settle";

test.use({ viewport: { width: 390, height: 844 } });

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

/** CSP 違規、頁面錯誤、style 屬性；測試刻意觸發的 4xx 以外不可有 console 錯誤 */
async function guard(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if ((m.type() === "error" || m.type() === "warning") && !/status of 4(0[019]|29)/.test(m.text())) errors.push(m.text());
  });
  await page.addInitScript(() => {
    document.addEventListener("securitypolicyviolation", (e) => {
      (window as unknown as { __v: string[] }).__v = [...((window as unknown as { __v?: string[] }).__v ?? []), e.effectiveDirective];
    });
  });
  return async () => {
    expect(await page.evaluate(() => (window as unknown as { __v?: string[] }).__v ?? [])).toEqual([]);
    expect(errors).toEqual([]);
    expect(await page.locator("[style]").count()).toBe(0);
  };
}

/** 整頁不水平捲動 */
async function noHScroll(page: Page, what: string) {
  const over = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  expect(over, what).toBeLessThanOrEqual(0);
}

test.beforeEach(({ page }) => track(page));

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/approvals?reset=1");
  await request.get("/__e2e/reset");
});

test("手機：導覽收成抽屜 (預設關閉，換頁、Esc、點背景關閉)；跳到主要內容；每頁不水平捲動", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  const nav = page.getByRole("navigation", { name: "主要" });
  const tog = page.getByRole("button", { name: "開啟導覽" });
  await expect(nav).toBeHidden();
  await expect(tog).toHaveAttribute("aria-expanded", "false");
  // 頂列的按鈕至少 44px
  expect((await tog.boundingBox())!.height).toBeGreaterThanOrEqual(44);
  // 開啟 → 點導覽項目換頁後關閉
  await tog.click();
  await expect(nav).toBeVisible();
  await expect(page.getByRole("button", { name: "關閉導覽" }).first()).toHaveAttribute("aria-expanded", "true");
  await nav.getByRole("link", { name: /^任務/ }).click();
  await expect(page).toHaveURL(/#\/tasks/);
  await expect(nav).toBeHidden();
  // Esc 關閉，焦點回到開關
  await tog.click();
  await expect(nav).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(nav).toBeHidden();
  await expect(tog).toBeFocused();
  // 點背景關閉
  await tog.click();
  await page.locator(".nav-back").click({ position: { x: 370, y: 400 } });
  await expect(nav).toBeHidden();
  // 跳到主要內容：第一個 Tab
  await page.goto("/#/approvals");
  await page.reload();
  await expect(page.locator("main h1")).toHaveCount(1);
  await page.keyboard.press("Tab");
  const skip = page.getByRole("link", { name: "跳到主要內容" });
  await expect(skip).toBeFocused();
  await expect(skip).toBeInViewport();
  await skip.press("Enter");
  await expect(page.locator("#main")).toBeFocused();
  // 每頁不水平捲動
  for (const r of ["#/", "#/agents", "#/agents/main", "#/chats", "#/auto", "#/tasks", "#/approvals", "#/environments", "#/audit/host", "#/system", "#/settings/general"]) {
    await page.goto(`/${r}`);
    await expect(page.locator("main h1")).toHaveCount(1);
    await settle(page);
    await noHScroll(page, r);
  }
  await done();
});

test("手機：篩選收成按鈕 (顯示已套用的數量)；稽核為卡片並依日期分組；內層選單為下拉", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/audit/host");
  const filters = page.locator(".filters");
  const tog = filters.getByRole("button", { name: /^篩選/ });
  await expect(tog).toHaveText("篩選");
  await expect(page.locator(".filters-body")).toBeHidden();
  await tog.click();
  await expect(page.locator(".filters-body")).toBeVisible();
  await page.getByRole("combobox", { name: "類別", exact: true }).click();
  await page.getByRole("option", { name: "登入", exact: true }).click();
  await expect(tog).toHaveText("篩選 (1)");
  // 日期列 + 卡片 (表頭隱藏，每列是一張卡)
  await expect(page.locator("tr.au-day").first()).toHaveText(/^\d{4}-\d{2}-\d{2}/);
  await expect(page.locator("table.au-table thead")).toBeHidden();
  const row = page.locator("table.au-table tbody tr:not(.au-day)").first();
  const box = (await row.boundingBox())!;
  expect(box.width).toBeLessThanOrEqual(390);
  expect(await row.evaluate((e) => getComputedStyle(e).display)).not.toBe("table-row");
  // 內層選單：下拉 (換頁)
  const sub = page.getByRole("navigation", { name: "稽核" });
  await expect(sub.getByRole("link")).toHaveCount(0);
  await sub.getByRole("combobox", { name: "稽核" }).click();
  await page.getByRole("option", { name: "Tool", exact: true }).click();
  await expect(page).toHaveURL(/#\/audit\/tools/);
  await page.goto("/#/settings/general");
  await page.getByRole("navigation", { name: "設定" }).getByRole("combobox", { name: "設定" }).click();
  await page.getByRole("option", { name: "版本", exact: true }).click();
  await expect(page).toHaveURL(/#\/settings\/version$/);
  await noHScroll(page, "settings/version");
  await done();
});

test("手機：核准的按鈕一列平分且至少 44px 高", async ({ page, request }) => {
  const done = await guard(page);
  await request.get("/__e2e/approvals?reset=1&more=1");
  await login(page);
  await page.goto("/#/approvals");
  const card = page.locator("article.ap-card").first();
  const ok = (await card.getByRole("button", { name: "核准" }).boundingBox())!;
  const no = (await card.getByRole("button", { name: "拒絕" }).boundingBox())!;
  const c = (await card.boundingBox())!;
  expect(ok.height).toBeGreaterThanOrEqual(44);
  expect(Math.abs(ok.width - no.width)).toBeLessThanOrEqual(2);
  expect(ok.width + no.width).toBeGreaterThan(c.width * 0.7);
  expect(Math.round(ok.y)).toBe(Math.round(no.y));
  await noHScroll(page, "approvals");
  await done();
});

test("手機：小型按鈕與圖示按鈕至少 44px (總覽卡片的核准與拒絕、白名單的暫停、側邊面板的關閉)", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  const tall = async (name: string | RegExp, scope = page.locator("main")) => {
    const b = scope.getByRole("button", { name }).first();
    await b.scrollIntoViewIfNeeded();
    expect((await b.boundingBox())!.height, String(name)).toBeGreaterThanOrEqual(44);
  };
  await tall("拒絕");
  await tall("核准");
  await page.goto("/#/settings/network");
  await tall(/^暫停 /);
  // 列高跟著按鈕，相鄰兩列的按鈕不重疊
  const pause = page.locator("main").getByRole("button", { name: /^暫停 / });
  const [a, b] = [(await pause.nth(0).boundingBox())!, (await pause.nth(1).boundingBox())!];
  expect(b.y).toBeGreaterThanOrEqual(a.y + a.height);
  await page.goto("/#/tasks?id=12");
  await expect(page.locator(".blade-h h2")).toContainText("修正登入流程");
  await settle(page);
  await tall("關閉", page.getByRole("complementary", { name: "詳細" }));
  await noHScroll(page, "tasks");
  await done();
});

test("手機：全部對話與單一對話分開；對話在導覽的抽屜；權限詢問的按鈕平分一列", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/chats");
  // 全部對話 (不自動打開第一個對話)
  await expect(page).toHaveURL(/#\/chats$/);
  await page.getByRole("button", { name: "開啟導覽" }).click();
  await page.getByRole("navigation").getByRole("link", { name: "新增對話" }).click();
  const pane = page.getByRole("region", { name: "新對話" });
  const first = pane.getByRole("textbox", { name: "第一句" });
  await first.fill("在 team/app 加上匯出 CSV");
  await first.press("Enter");
  await expect(page).toHaveURL(/#\/chats\/[0-9a-f-]{36}$/);
  const card = page.getByRole("region", { name: "權限詢問" });
  const allow = (await card.getByRole("button", { name: "允許" }).boundingBox())!;
  const deny = (await card.getByRole("button", { name: "拒絕" }).boundingBox())!;
  expect(allow.height).toBeGreaterThanOrEqual(44);
  expect(Math.abs(allow.width - deny.width)).toBeLessThanOrEqual(2);
  await noHScroll(page, "chat");
  // 待辦：權限詢問不能略過
  await page.getByRole("banner").getByRole("link", { name: /^待辦/ }).click();
  const list = page.getByRole("region", { name: "審核", exact: true });
  await expect(list).toContainText("權限詢問");
  await noHScroll(page, "inbox");
  await expect(list.getByRole("button", { name: /^略過：.*權限詢問/ })).toHaveCount(0);
  // 導覽的抽屜：對話清單，點了關閉抽屜
  await page.getByRole("button", { name: "開啟導覽" }).click();
  const nav = page.getByRole("navigation", { name: "主要" });
  await expect(nav.locator(".navc-row")).toHaveCount(1);
  await nav.getByRole("link", { name: "全部對話" }).click();
  await expect(page).toHaveURL(/#\/chats$/);
  await expect(nav).toBeHidden();
  await expect(page.locator(".ch-row")).toHaveCount(1);
  await done();
});

test("手機：登入嘗試太多次時倒數，時間到才能再按；複製重建的指令", async ({ page, context }) => {
  const done = await guard(page);
  await page.goto("/");
  await page.getByLabel("帳號").fill("throttled");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  const btn = page.locator("form button[type=submit]");
  await expect(btn).toHaveText(/^登入 \([12]\)$/);
  await expect(btn).toBeDisabled();
  await expect(page.getByRole("alert")).toContainText(/嘗試太多次，[12] 秒後可再試/);
  await expect(btn).toHaveText("登入", { timeout: 4000 });
  await expect(btn).toBeEnabled();
  // 複製：agent image 過舊時的重建指令 (頁面不允許讀剪貼簿，改記下寫入的內容)
  await context.grantPermissions(["clipboard-write"]);
  await page.addInitScript(() => {
    const w = window as unknown as { __copied?: string };
    const orig = navigator.clipboard.writeText.bind(navigator.clipboard);
    navigator.clipboard.writeText = (t: string) => {
      w.__copied = t;
      return orig(t);
    };
  });
  await login(page);
  await page.goto("/#/settings/version");
  const copy = page.getByRole("button", { name: "複製重建的指令" });
  await copy.click();
  await expect(copy).toHaveAttribute("title", "已複製");
  expect(await page.evaluate(() => (window as unknown as { __copied?: string }).__copied)).toBe("uran start --rebuild");
  await done();
});

test("手機：稽核的下拉完整顯示；「允許」不折行；任務的狀態、已處理的核准不被切掉", async ({ page, request }) => {
  await request.get("/__e2e/approvals?reset=1&add=1&more=1");
  await login(page);
  for (const t of ["summary", "host", "hosts", "packages", "tools"]) {
    await page.goto(`/#/audit/${t}`);
    await settle(page);
    expect((await page.locator(".subnav-drop").boundingBox())!.height, t).toBeGreaterThanOrEqual(52);
  }
  await page.goto("/#/audit/hosts");
  const allow = page.locator(".au-allow").first();
  const lines = await allow.evaluate((e) => {
    const r = document.createRange();
    r.selectNodeContents(e);
    return r.getBoundingClientRect().height;
  });
  expect(lines).toBeLessThan(24);
  await page.goto("/#/tasks?status=all");
  const st = page.locator("td.tk-st .st");
  await expect(st.first()).toBeVisible();
  for (const s of await st.all()) expect((await s.boundingBox())!.height).toBeLessThan(26);
  await page.goto("/#/approvals?status=done");
  await expect(page.locator(".ap-line").first()).toBeVisible();
  for (const l of await page.locator(".ap-line").all()) expect(await l.evaluate((e) => e.scrollWidth - e.clientWidth)).toBeLessThanOrEqual(0);
});

test("手機：輸入框至少 44px 高", async ({ page }) => {
  await login(page);
  // 資料庫的轉送在開啟後才顯示
  await page.goto("/#/settings/features");
  await page.getByRole("switch", { name: "資料庫" }).click();
  await page.locator(".savebar").getByRole("button", { name: "儲存" }).click();
  await expect(page.getByRole("status")).toContainText("已儲存");
  for (const [r, name] of [["#/settings/db", "db_forward_port"], ["#/settings/secrets", "gitlab-bot-token"], ["#/environments/_new", "name"]] as const) {
    await page.goto(`/${r}`);
    const box = (await page.locator(`#main input[name="${name}"]`).boundingBox())!;
    expect(box.height, r).toBeGreaterThanOrEqual(44);
  }
});

test("手機：ⓘ 按一下顯示完整的說明，不超出畫面；Esc 收起", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  const tip = page.locator(".tip-layer");
  for (const r of ["#/settings/modes", "#/settings/network", "#/settings/registries", "#/agents/main?section=repos", "#/environments"]) {
    await page.goto(`/${r}`);
    await settle(page);
    const info = page.locator("#main .set-info-btn").last();
    await info.click();
    await expect(tip, r).toBeVisible();
    await expect(tip).toHaveText((await info.getAttribute("data-tip"))!);
    const b = (await tip.boundingBox())!;
    expect(b.x, r).toBeGreaterThanOrEqual(0);
    expect(b.x + b.width, r).toBeLessThanOrEqual(390);
    expect(b.y, r).toBeGreaterThanOrEqual(0);
    expect(b.y + b.height, r).toBeLessThanOrEqual(844);
    await page.keyboard.press("Escape");
    await expect(tip).toBeHidden();
  }
  await done();
});

test("更窄的手機：頂列不超出畫面，待核准為 99+ 時按鈕仍在畫面內", async ({ page }) => {
  await page.request.get("/__e2e/approvals?many=120");
  await login(page);
  await expect(page.getByRole("banner")).toContainText("99+");
  for (const w of [390, 375, 360, 320]) {
    await page.setViewportSize({ width: w, height: 800 });
    await noHScroll(page, String(w));
    const user = (await page.locator(".hdr-user").boundingBox())!;
    expect(user.x + user.width, String(w)).toBeLessThanOrEqual(w);
    // 配額以外的按鈕維持 44px (320px 放不下，為 38px)
    for (const b of await page.locator(".navtog, .hdr .menu-wrap > .hdr-btn, .hdr-user").all()) expect((await b.boundingBox())!.width, String(w)).toBeGreaterThanOrEqual(w === 320 ? 38 : 44);
  }
});

test("手機的任務頁：流程收成一行摘要，按下展開；沒有對話欄，表格不比畫面寬", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/tasks");
  const sum = page.getByRole("region", { name: "任務總覽" }).getByRole("button", { name: /佇列中/ });
  const flow = page.getByRole("list", { name: "流程" });
  await expect(sum).toHaveAttribute("aria-expanded", "false");
  await expect(flow).toBeHidden();
  await expect(page.locator("#main tbody tr").first()).toBeVisible();
  await expect(page.getByRole("columnheader", { name: "對話" })).toBeHidden();
  const wrap = page.locator("#main .tablewrap");
  expect(await wrap.evaluate((e) => e.scrollWidth - e.clientWidth)).toBeLessThanOrEqual(0);
  // 清單有一半以上的畫面高
  expect((await wrap.boundingBox())!.height).toBeGreaterThan(422);
  await sum.click();
  await expect(sum).toHaveAttribute("aria-expanded", "true");
  await expect(flow).toBeVisible();
  await done();
});

test("手機的用量趨勢圖：文字不跟著圖縮小", async ({ page }) => {
  await login(page);
  await page.goto("/#/usage");
  const label = page.locator(".us-trend text").first();
  await expect(label).toBeVisible();
  // 實際顯示的字級 = font-size × viewBox 的縮放
  await expect
    .poll(() => label.evaluate((t) => parseFloat(getComputedStyle(t).fontSize) * (t as unknown as SVGGraphicsElement).getScreenCTM()!.a))
    .toBeGreaterThanOrEqual(9.5);
});

test.describe("觸控", () => {
  test.use({ hasTouch: true, isMobile: true });
  test("Agent 回覆的「回覆」與複製鈕在訊息下方靠左，一直看得到，按得到", async ({ page }) => {
    const { main } = (await (await page.request.get("/__e2e/coordinator")).json()) as { main: number };
    await login(page);
    await page.goto(`/#/chats/${main}`);
    const msg = page.locator(".ch-text").first();
    const copy = msg.locator(".ch-copy");
    await expect(copy).toBeVisible();
    const [m, c, p] = [(await msg.boundingBox())!, (await copy.locator("svg").first().boundingBox())!, (await msg.locator("p").last().boundingBox())!];
    expect(c.y).toBeGreaterThanOrEqual(p.y + p.height);
    expect(Math.abs(c.x - m.x)).toBeLessThan(16);
    await expect(copy.getByRole("button")).toHaveCount(2);
    for (const one of await copy.getByRole("button").all()) {
      const b = (await one.boundingBox())!;
      expect(Math.min(b.width, b.height)).toBeGreaterThanOrEqual(44);
    }
  });
});
