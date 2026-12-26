// 加入的主機：清單合在一起、同編號的項目在各自的那一台操作、連不上時照常使用 (docs/hosts.md)

import { expect, test, type APIRequestContext, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/approvals?reset=1");
  await request.get("/__e2e/reset");
});

// 測試在 Node 執行，但不安裝 @types/node：只宣告用到的
declare const Buffer: { from(s: string): never };

const seg = (page: Page) => page.getByRole("group", { name: "主機" });

test("沒有加入主機時不出現主機的介面", async ({ page }) => {
  await login(page);
  for (const at of ["#/", "#/tasks", "#/approvals", "#/chats", "#/agents"]) {
    await page.goto(`/${at}`);
    await expect(page.locator("#main h1").first()).toBeAttached();
    await expect(page.locator(".host-pick, .host-tag, .hdr-hosts")).toHaveCount(0);
  }
});

test("系統頁看其他主機的狀態，加入與移除連到設定；其他主機的系統頁沒有", async ({ page, request }) => {
  await login(page);
  await page.goto("/#/system");
  await page.getByRole("button", { name: "其他主機" }).click();
  const panel = page.locator(".blade");
  await expect(panel.getByRole("link", { name: "設定 → 主機連線" })).toHaveAttribute("href", "#/settings/hosts");
  await expect(panel.locator(".hosts-list")).toHaveCount(0);
  await request.get("/__e2e/hosts?set=build-box");
  await page.reload();
  await page.getByRole("button", { name: "其他主機" }).click();
  await expect(panel.locator("li")).toContainText("已連線");
  await page.goto("/#/system");
  await seg(page).getByRole("button", { name: "build-box" }).click();
  await expect(page.getByRole("button", { name: "其他主機" })).toHaveCount(0);
  await expect(panel).toHaveCount(0);
});

const HOW = { name: "編輯指引", exact: true };
const how = (page: Page, label: string) => page.locator(".frow").filter({ has: page.getByText(label, { exact: true }) });

test("主機連線：看得到連線與指紋，指令寫明在哪台執行並帶目前的值", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box&follow=" + encodeURIComponent(JSON.stringify({ done: true })));
  await login(page);
  await page.goto("/#/settings/hosts");
  const card = page.getByRole("region", { name: "build-box" });
  await expect(card).toContainText("puck@build-box.local");
  await expect(card).toContainText("SHA256:build-box");
  const direct = how(page, "可以指揮 manager 的 Agent");
  await direct.getByRole("button", HOW).click();
  await expect(direct.locator(".term")).toContainText("在 manager 的終端機執行");
  await expect(direct.locator("code")).toHaveText(["uran host direct build-box --agent main", "uran host direct build-box --stop"]);
  // 不再跟著：在那台執行，帶它的資料目錄
  const follow = how(page, "build-box 的設定");
  await expect(follow).toContainText("跟著 manager");
  await follow.getByRole("button", HOW).click();
  await expect(follow.locator(".term")).toContainText("在 build-box 的終端機執行");
  await expect(follow.locator("code")).toHaveText("URAN_HOME='/srv/my uran' uran host allow 'ssh-ed25519 AAAAC3Nzabuild-box uran-host-build-box'");
  await expect(how(page, "允許連線")).toContainText("關閉");
  // 那一台自己的：允許連線、連進來的電腦、跟著誰
  await page.goto("/#/h/build-box/settings/hosts");
  await expect(how(page, "允許連線")).toContainText("開啟");
  await expect(how(page, "電腦")).toContainText("mac");
  const led = how(page, "設定跟著");
  await led.getByRole("button", HOW).click();
  await expect(led.locator("code")).toContainText("uran host allow 'ssh-ed25519 AAAAC3Nzabuild-box uran-host-build-box'");
  await expect(page.getByRole("button", { name: "怎麼加入" })).toHaveCount(0);
});

test("只能在終端機改的設定：每台不同的在那台改，跟著的到這台電腦改", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box&follow=" + encodeURIComponent(JSON.stringify({ done: true })));
  await login(page);
  await page.goto("/#/h/build-box/settings/webui");
  const port = how(page, "Port");
  await port.getByRole("button", HOW).click();
  await expect(port.locator(".term")).toContainText("在 build-box 的終端機執行：");
  await expect(port.locator("code").first()).toHaveText("URAN_HOME='/srv/my uran' uran config set web.port 1781 --yes");
  await page.goto("/#/h/build-box/settings/agent");
  const apt = how(page, "額外 Ubuntu 套件");
  await apt.getByRole("button", HOW).click();
  await expect(apt.locator(".term")).toContainText("在 manager 的終端機執行，build-box 會跟著改：");
  await expect(apt.locator("code").first()).toHaveText(/^uran config set agent\.apt_packages '.+' --yes$/);
});

test("任務合在一起；選一台後只看它的，換頁還在", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/tasks");
  const rows = page.locator("tbody tr").filter({ hasText: "修正登入流程" });
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(1).locator(".host-tag-n")).toHaveText("build-box");
  await rows.nth(1).getByRole("link", { name: /修正登入流程/ }).click();
  await expect(page).toHaveURL(/#\/h\/build-box\/tasks\?id=12/);
  await seg(page).getByRole("button", { name: "build-box" }).click();
  await expect(rows).toHaveCount(1);
  await seg(page).getByRole("button", { name: "manager" }).click();
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).not.toContainText("(build-box)");
  await page.goto("/#/");
  await expect(seg(page).getByRole("button", { name: "manager" })).toHaveAttribute("aria-pressed", "true");
});

test("同編號的核准只送到它所在的那一台", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/approvals");
  const card = page.locator("article").filter({ has: page.locator(".host-tag", { hasText: "build-box" }) });
  await expect(card).toHaveCount(1);
  await card.getByRole("button", { name: "拒絕" }).click();
  await expect.poll(async () => ((await (await request.get("/__e2e/host-calls")).json()) as { host: string; path: string }[]).map((c) => `${c.host} ${c.path}`)).toEqual([expect.stringMatching(/^build-box \/api\/approvals\/\d+\/deny$/)]);
  // 這台電腦的同一個編號沒有動
  await expect(page.locator("article").filter({ hasNot: page.locator(".host-tag") })).toHaveCount(1);
});

const lamp = (page: Page) => page.getByRole("button", { name: /^主機連線/ });

test("一台連不上：頂列亮紅燈並寫名稱，點開看原因；頁面上沒有橫幅，其他的照常", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box,old-mac:failed");
  await login(page);
  await page.goto("/#/tasks");
  await expect(lamp(page)).toHaveText("old-mac");
  await expect(lamp(page).locator(".hs-lamp")).toHaveClass(/off/);
  await expect(page.locator(".offline")).toHaveCount(0);
  await expect(page.locator("tbody tr").filter({ hasText: "修正登入流程" })).toHaveCount(2);
  await lamp(page).click();
  const items = page.locator(".hs-panel li");
  // 連不上的排前面
  await expect(items.first()).toContainText("old-mac");
  await expect(items.first()).toContainText("已斷線2 分鐘");
  await expect(items.first()).toContainText(/下次重試\d+ 秒後/);
  await expect(items.nth(1)).toContainText("延遲18 ms");
  await page.getByRole("link", { name: "管理主機" }).click();
  await expect(page).toHaveURL(/#\/system$/);
  await expect(page.locator(".blade")).toContainText("設定 → 主機連線");
  // 兩台以上寫幾台
  await request.get("/__e2e/hosts?set=build-box,old-mac:failed,lab:version");
  await page.reload();
  await expect(lamp(page)).toHaveText("2 台");
});

test("選主機：連不上的加驚嘆號，移上去才看到原因；窄螢幕點一下看", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=vm:failed");
  await login(page);
  await page.goto("/#/h/vm/settings");
  const vm = seg(page).getByRole("button", { name: /^vm/ });
  await expect(vm).toHaveAccessibleName(/連不上：/);
  await expect(vm.locator(".tipb")).toHaveText("!");
  const tip = page.locator(".tip-layer");
  await expect(tip).toBeHidden();
  await vm.hover();
  await expect(tip).toBeVisible();
  await expect(tip).toContainText("連不上：");
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole("img", { name: /^連不上：/ }).click();
  await expect(tip).toContainText("連不上：");
});

test("設定讀不到：每一頁的讀取失敗都置中、有重試，不蓋到下方的卡片", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=vm:failed");
  await login(page);
  for (const at of ["settings/general", "settings/hosts", "settings/secrets", "settings/modes", "settings/version", "settings/claude", "agents", "agents/main", "environments", "environments/default", "flows"]) {
    await page.goto(`/#/h/vm/${at}`);
    const failed = page.locator(".loadf").first();
    await expect(failed, at).toBeVisible();
    await expect(failed.getByRole("button", { name: "重試" })).toBeVisible();
    const [box, text, mark] = await Promise.all([failed.boundingBox(), failed.locator(".loadf-t").boundingBox(), failed.locator(".tipb").boundingBox()]);
    // 驚嘆號與文字同一行、置中
    expect(Math.abs(mark!.y + mark!.height / 2 - (text!.y + text!.height / 2)), at).toBeLessThan(2);
    expect(Math.abs(text!.x + text!.width / 2 - (box!.x + box!.width / 2)), at).toBeLessThan(2);
    const card = page.locator(".loadf ~ .fcard:visible, .empty:has(.loadf) ~ .fcard:visible").first();
    if ((await card.count()) > 0) expect((await card.boundingBox())!.y, at).toBeGreaterThanOrEqual(box!.y + box!.height);
  }
});

test("短暫斷線只閃黃燈，滿 30 秒才寫出是哪一台", async ({ page, request }) => {
  const since = Date.now() - 26_000;
  await request.get(`/__e2e/hosts?set=vm:connecting&link=${encodeURIComponent(JSON.stringify({ vm: { since_ms: since } }))}`);
  await login(page);
  await expect(lamp(page).locator(".hs-lamp")).toHaveClass(/try/);
  await expect(lamp(page)).toHaveAccessibleName("主機連線：vm 重新連線中");
  await expect(lamp(page)).toHaveText("");
  await expect(lamp(page).locator(".hs-lamp")).toHaveClass(/off/, { timeout: 15_000 });
  await expect(lamp(page)).toHaveText("vm");
});

test("斷線時送訊息：留在對話裡並寫出原因，連上後重試", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=vm");
  const { main } = (await (await request.get("/__e2e/coordinator")).json()) as { main: string };
  await login(page);
  await page.goto(`/#/h/vm/chats/${main}`);
  const box = page.locator("form.cmp textarea").first();
  await box.fill("繼續");
  await request.get("/__e2e/hosts?set=vm:failed");
  await expect(lamp(page)).toHaveText("vm");
  await box.press("Enter");
  const out = page.locator(".ch-out");
  await expect(out).toContainText("繼續");
  await expect(out.getByRole("alert")).toContainText(/沒有送出：.*vm/);
  await expect(page.locator(".msgbar")).toHaveCount(0);
  await request.get("/__e2e/hosts?set=vm");
  await expect(lamp(page)).toHaveText("");
  await out.getByRole("button", { name: "重試" }).click();
  await expect(out).toHaveCount(0);
});

test("窄螢幕、三台以上或名稱太長時以下拉選主機", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box,old-mac");
  await login(page);
  await page.goto("/#/tasks");
  const drop = page.locator(".host-pick").getByRole("combobox");
  await expect(drop).toBeVisible();
  await expect(seg(page)).toHaveCount(0);
  await page.setViewportSize({ width: 390, height: 844 });
  await request.get("/__e2e/hosts?set=build-box");
  await page.reload();
  // 不收進「篩選」按鈕
  await drop.click();
  await page.getByRole("option", { name: "build-box" }).click();
  await expect(page.locator("tbody tr").filter({ hasText: "修正登入流程" })).toHaveCount(1);
});

test("每一頁都有主機選單：清單在篩選列，其他頁在標題旁", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  for (const at of ["", "chats", "tasks", "approvals"]) {
    await page.goto(`/#/${at}`);
    await expect(page.locator(".host-pick-filter"), at).toHaveCount(1);
  }
  for (const at of ["usage", "audit", "audit/daemon", "schedules", "system", "agents", "environments", "settings", "flows"]) {
    await page.goto(`/#/${at}`);
    await expect(page.locator(".host-pick-title"), at).toHaveCount(1);
  }
  await page.goto("/#/chats/new");
  await expect(page.locator("form.cmp .host-pick-composer").getByRole("combobox")).toHaveText(/manager/);
});

const calls = async (request: APIRequestContext) => (await (await request.get("/__e2e/host-calls")).json()) as { host: string; path: string; body: Record<string, unknown> }[];

test("稽核看全部：各台照時間排在一起，允許加到那一台，往下接著讀", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/audit/hosts");
  const rows = page.locator("tbody tr:not(.au-day)");
  const far = rows.filter({ has: page.locator(".host-tag", { hasText: "build-box" }) });
  await expect(far.first()).toBeVisible();
  await far.first().getByRole("button", { name: "允許" }).click();
  await expect(page.getByRole("dialog")).toContainText("build-box");
  await page.getByRole("dialog").getByRole("button", { name: "允許" }).click();
  await expect.poll(async () => (await calls(request)).map((c) => `${c.host} ${c.path}`)).toEqual(["build-box /api/settings/network"]);
  // 每按一次就多一些，按到底後按鈕消失
  const more = page.getByRole("button", { name: "顯示更早的" });
  for (let i = 0; i < 20 && (await more.count()) > 0; i++) {
    const n = await rows.count();
    await more.click();
    await expect.poll(() => rows.count()).toBeGreaterThan(n);
  }
  await expect(more).toHaveCount(0);
  expect(await far.count()).toBe((await rows.count()) / 2);
  // log 一次看一台
  await page.goto("/#/audit/daemon");
  await expect(seg(page).getByRole("button")).toHaveText(["manager", "build-box"]);
});

test("由一台的項目連到的稽核只看那一台，也可以改看全部", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/h/build-box/audit/host?q=e");
  await expect(seg(page).getByRole("button", { name: "build-box" })).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByRole("columnheader", { name: "主機" })).toHaveCount(0);
  await seg(page).getByRole("button", { name: "全部" }).click();
  await expect(page).toHaveURL(/#\/audit\/host$/);
  await expect(page.getByRole("columnheader", { name: "主機" })).toHaveCount(1);
});

test("排程看全部：暫停、修改、新增都送到那一台", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/schedules");
  const row = page.locator("tbody tr").filter({ hasText: "整理前一天的 MR (build-box)" });
  await row.getByRole("button", { name: /^暫停/ }).click();
  await expect.poll(async () => (await calls(request)).length).toBe(1);
  await row.getByRole("button", { name: /^整理前一天/ }).click();
  const dlg = page.getByRole("dialog");
  await expect(dlg.getByRole("combobox", { name: "主機" })).toHaveCount(0);
  await dlg.locator("button[type=submit]").click();
  await expect(dlg).toBeHidden();
  await page.getByRole("button", { name: "新增排程" }).click();
  await dlg.getByRole("combobox", { name: "主機" }).click();
  await page.getByRole("option", { name: "build-box" }).click();
  await dlg.getByLabel("名稱").fill("在那台跑");
  await dlg.getByRole("textbox", { name: "內容" }).fill("看 CI");
  await dlg.locator("button[type=submit]").click();
  await expect(dlg).toBeHidden();
  expect((await calls(request)).map((c) => `${c.host} ${c.path}`)).toEqual(["build-box /api/schedules/act", "build-box /api/schedules/save", "build-box /api/schedules/save"]);
});

test("用量看全部：合計等於各台相加，session 的詳細讀那一台的", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/usage");
  const byHost = page.locator(".us-card").filter({ has: page.getByRole("heading", { name: "依主機" }) }).locator("tbody tr");
  await expect(byHost).toHaveCount(2);
  const counts = await byHost.locator("td:nth-child(2)").allTextContents();
  await expect(page.locator(".us-tiles")).toContainText(`${Number(counts[0]) + Number(counts[1])}Sessions`);
  const read = page.waitForRequest((r) => new URL(r.url()).pathname === "/api/h/build-box/usage/session");
  await page.locator("tr").filter({ has: page.locator(".host-tag", { hasText: "build-box" }) }).getByRole("button").first().click();
  await read;
});

test("系統頁的拓樸看全部：每台一個框，路徑跨過 SSH；流量由前後兩次算出", async ({ page, request }) => {
  await page.setViewportSize({ width: 1440, height: 1100 });
  await request.get("/__e2e/hosts?set=build-box,old-mac:failed&net=1");
  await login(page);
  await page.goto("/#/system?view=map");
  await expect(page.locator(".ta-band")).toHaveCount(3);
  await expect(page.locator(".ta-pill")).toHaveText(["SSH 已連上", "SSH 斷線"]);
  await page.locator(".ta-bar").getByRole("combobox").click();
  await page.getByRole("option", { name: "開轉送的 port" }).click();
  await expect(page.locator(".ta-strip > p").last()).toHaveText(/瀏覽器.*uran core.*build-box.*uran core.*Agent/);
  await expect(page.locator(".tp-line.ta-ssh.on")).toHaveCount(1);
  // 選服務、看它的 log：讀那一台的
  const box = page.locator(".tp-node[aria-label^='build-box，套件 proxy']");
  await box.focus();
  await box.press("Enter");
  await expect(box).toHaveAttribute("aria-pressed", "true");
  const log = page.waitForRequest((r) => new URL(r.url()).pathname === "/api/h/build-box/logs");
  await page.locator(".ta-strip").getByRole("button", { name: "看 log" }).click();
  await log;
  await expect(page.locator(".blade h2 .host-tag-n")).toHaveText("build-box");
  await expect(page.locator(".ta-rate").first()).toHaveText(/^\d+\.\d MiB\/s$/, { timeout: 20_000 });
  // 收合
  await page.getByRole("button", { name: /^build-box，/ }).first().click();
  await expect(page.locator(".tp-node[aria-label^='build-box，']")).toHaveCount(0);
});

test("系統頁的清單看全部：套用送到那一台", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/system");
  await expect(page.locator(".sys-group")).toHaveText(["manager", "build-box"]);
  await page.locator(".sys-outdated").filter({ hasText: "build-box" }).getByRole("button", { name: "套用" }).click();
  await expect.poll(async () => (await calls(request)).map((c) => `${c.host} ${c.path}`)).toEqual(["build-box /api/system/apply"]);
});

test("系統頁看全部：連不上、讀不到的主機照樣列出並說明；連上後自動更新", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box,old-mac:failed&broken=/api/system");
  await login(page);
  await page.goto("/#/system");
  await expect(page.locator(".sys-group")).toHaveText(["manager", "build-box", "old-mac"]);
  const why = page.locator(".sys-grid td.empty");
  await expect(why).toHaveText([/讀取失敗，會自動再試/, /連不上/]);
  await expect(why.nth(0).locator("[data-tip]")).toHaveAttribute("data-tip", "容器引擎沒有及時回應");
  await expect(why.nth(1).locator("[data-tip]")).toHaveAttribute("data-tip", /Connection refused/);
  await request.get("/__e2e/hosts?set=build-box,old-mac");
  await expect(why).toHaveCount(0, { timeout: 15_000 });
});

test("主機重新連上後，停在讀取失敗的頁面自動重讀", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box:failed");
  await login(page);
  await page.goto("/#/h/build-box/settings/secrets");
  await expect(page.getByText("讀取失敗")).toBeVisible();
  await request.get("/__e2e/hosts?set=build-box");
  await expect(page.getByLabel("github", { exact: false }).or(page.locator("input[type=password]")).first()).toBeVisible({ timeout: 15_000 });
  await expect(page.getByText("讀取失敗")).toHaveCount(0);
});

test("Secret：逐台列出狀態；沒填新值時送 manager 現有的，值不經過網頁", async ({ page, request }) => {
  await request.get(`/__e2e/hosts?set=build-box,old-mac:failed&follow=${encodeURIComponent(JSON.stringify({ done: true, restart: false, encrypted: false }))}`);
  await login(page);
  await page.goto("/#/settings/secrets");
  const row = page.getByRole("group", { name: "gitlab-bot-token 在各台主機" });
  await expect(row.locator(":scope > div")).toHaveCount(3);
  await expect(row.locator(":scope > div").first()).toContainText(/manager.*設定於/);
  await expect(row.getByRole("checkbox", { name: "gitlab-bot-token 同步至 old-mac" })).toBeDisabled();
  // manager 沒有值時不能勾，並說明原因
  const none = page.locator(".sec-hosts").filter({ hasText: "manager 還沒有值，先填入新值才能同步" }).first();
  await expect(none.getByRole("checkbox").first()).toBeDisabled();
  const save = page.getByRole("button", { name: /^儲存/ });
  await row.getByRole("checkbox", { name: "gitlab-bot-token 同步至 build-box" }).check();
  await expect(row).toContainText("沒有加密存放");
  await save.click();
  await expect(page.getByText("已同步至 build-box")).toBeVisible();
  expect(await (await request.get("/__e2e/secret-copies")).json()).toEqual([{ name: "gitlab-bot-token", host: "build-box" }]);
  expect(await (await request.get("/__e2e/secret-writes")).json()).toEqual([]);
  expect(await calls(request)).toEqual([]);
  await expect(row.getByRole("checkbox", { checked: true })).toHaveCount(0);
});

test("那一台沒有允許時，它的設定只能看", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/h/build-box/agents");
  await expect(page.locator(".host-note")).toContainText("設定只能看");
  await expect(page.getByRole("button", { name: "新增 Agent" })).toBeDisabled();
  await seg(page).getByRole("button", { name: "manager" }).click();
  await expect(page).toHaveURL(/#\/agents$/);
  await expect(page.getByRole("button", { name: "新增 Agent" })).toBeEnabled();
});

const following = (f: object, egress?: string[]) => `/__e2e/hosts?set=build-box&follow=${encodeURIComponent(JSON.stringify({ done: true, restart: false, ...f }))}${egress ? `&link=${encodeURIComponent(JSON.stringify({ "build-box": { egress } }))}` : ""}`;

test("設定跟著這台電腦的主機：只能改每台不同的", async ({ page, request }) => {
  await request.get(following({}));
  await login(page);
  await page.goto("/#/h/build-box/settings/network");
  await expect(page.locator(".host-note")).toContainText("設定跟著 manager");
  await page.getByRole("button", { name: "新增", exact: true }).click();
  await expect(page.getByRole("dialog").locator("button[type=submit]")).toBeDisabled();
  await page.goto("/#/h/build-box/settings/agent");
  await page.getByRole("textbox", { name: "記憶體" }).fill("3g");
  await page.getByRole("button", { name: /^儲存/ }).click();
  await expect.poll(async () => ((await (await request.get("/__e2e/host-calls")).json()) as { path: string }[]).map((c) => c.path)).toEqual(["/api/settings/config"]);
  await page.goto("/#/h/build-box/settings/secrets");
  await expect(page.getByText("只能在 build-box 改")).toHaveCount(0);
  await expect(page.locator("input[type=password]").first()).toBeEnabled();
  await page.goto("/#/h/build-box/environments/default?section=ssh");
  await expect(page.getByRole("button", { name: "加入主機" })).toBeEnabled();
  // 有哪些 Secret 由 manager 決定
  await page.goto("/#/h/build-box/environments/default?section=secrets");
  await expect(page.getByRole("button", { name: "新增 Secret" })).toBeDisabled();
});

test("沒有跟著的主機：Secret 與金鑰只能看，manager 也不列出它", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/h/build-box/settings/secrets");
  await expect(page.getByText("只能在 build-box 改")).toBeVisible();
  await expect(page.locator("input[type=password]").first()).toBeDisabled();
  await page.goto("/#/h/build-box/environments/default?section=ssh");
  await expect(page.getByRole("button", { name: "加入主機" })).toBeDisabled();
  await page.goto("/#/environments/default?section=secrets");
  await page.getByRole("button", { name: "新增 Secret" }).click();
  await expect(page.getByRole("dialog").getByRole("group", { name: "同步至" })).toHaveCount(0);
});

type Call = { host: string; path: string; body: Record<string, unknown> };

test("在 manager 填一次，寫進選的主機；沒選的不送，失敗的說明是哪一台", async ({ page, request }) => {
  const locked = "the secrets of this uran are locked after a restart: enter the recovery code (uran encrypt unlock)";
  await request.get(`/__e2e/hosts?set=build-box,nas,vm,old-mac:failed&follow=${encodeURIComponent(JSON.stringify({ done: true, restart: false, encrypted: true }))}&link=${encodeURIComponent(JSON.stringify({ nas: { fail: locked } }))}`);
  await login(page);
  await page.goto("/#/environments/default?section=secrets");
  await page.getByRole("button", { name: "新增 Secret" }).click();
  const dialog = page.getByRole("dialog");
  const to = dialog.getByRole("group", { name: "同步至" });
  await expect(to.getByRole("checkbox", { checked: true })).toHaveCount(0);
  await expect(to.getByRole("checkbox", { name: "old-mac" })).toBeDisabled();
  await dialog.locator("[name=secret_name]").fill("SENTRY_TOKEN");
  await dialog.locator("[name=secret_value]").fill("sntrys-7Kq2mX9vB4tR8nW3");
  await to.getByRole("checkbox", { name: "build-box" }).check();
  await to.getByRole("checkbox", { name: "nas" }).check();
  await dialog.locator("button[type=submit]").click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("alert")).toContainText("並同步至 build-box。沒有同步至 nas：Secret 鎖著");
  await expect(page.locator("body")).not.toContainText("sntrys-7Kq2mX9vB4tR8nW3");
  const calls = ((await (await request.get("/__e2e/host-calls")).json()) as Call[]).sort((a, b) => (a.host < b.host ? -1 : 1));
  expect(calls.map((c) => c.host)).toEqual(["build-box", "nas"]);
  expect(calls[0]!.body).toMatchObject({ name: "SENTRY_TOKEN", value: "sntrys-7Kq2mX9vB4tR8nW3", create: false });
  // 選了主機卻沒填值：不送
  await page.getByRole("button", { name: "修改 SENTRY_TOKEN" }).click();
  await to.getByRole("checkbox", { name: "vm" }).check();
  await dialog.locator("button[type=submit]").click();
  await expect(dialog).toContainText("要寫進其他主機，請填入值");
});

test("registry 的憑證可以更換，並寫進選的主機", async ({ page, request }) => {
  await request.get(following({ missing: [{ kind: "registry", name: "registry-corp" }], encrypted: false }));
  await login(page);
  await page.goto("/#/settings/registries");
  await page.getByRole("button", { name: "新增", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.locator("[name=name]").fill("corp");
  await dialog.locator("[name=url]").fill("https://npm.corp.example/");
  await dialog.getByRole("combobox", { name: "認證" }).click();
  await page.getByRole("option", { name: "Bearer" }).click();
  await dialog.locator("[name=credential]").fill("npm_3kQ9xV7mT2wR5nB8");
  await dialog.locator("button[type=submit]").click();
  await page.getByRole("button", { name: "確認新增" }).click();
  await expect(page.locator(".ap-lack")).toContainText("還沒有值：build-box");
  await page.getByRole("button", { name: "更換 npm 的 corp 的憑證" }).click();
  await expect(dialog).toContainText("還沒有值");
  await expect(dialog).toContainText("沒有加密存放");
  await dialog.locator("[name=credential]").fill("npm_9sT4kW7bQ2xM6vR1");
  await dialog.getByRole("checkbox", { name: "build-box" }).check();
  await dialog.locator("button[type=submit]").click();
  await expect(page.getByText("已更換 corp 的憑證，並同步至 build-box")).toBeVisible();
  expect(await (await request.get("/__e2e/host-calls")).json()).toEqual([{ host: "build-box", path: "/api/settings/upstreams/credential", body: { name: "corp", url: "https://npm.corp.example/", credential: "npm_9sT4kW7bQ2xM6vR1" } }]);
});

test("系統頁列出跟著的進度、還缺的 Secret 與另外允許的", async ({ page, request }) => {
  await request.get(
    following({
      missing: [{ kind: "env_secret", environment: "web", name: "API_TOKEN" }],
      extras: [{ kind: "domain", value: "example.org" }],
      kept: ["old-agent"],
      encrypted: false,
    }),
  );
  await login(page);
  await page.goto("/#/system");
  await page.getByRole("button", { name: "其他主機" }).click();
  const panel = page.locator(".blade");
  await expect(panel).toContainText("設定跟著 manager");
  await expect(panel).toContainText("還缺 1 個 Secret 或金鑰");
  await expect(panel.getByRole("link", { name: "填入 build-box 的 API_TOKEN" })).toHaveAttribute("href", "#/h/build-box/environments/web?section=secrets");
  await expect(panel).toContainText("Secret 沒有加密存放");
  await expect(panel).toContainText("只在 build-box：old-agent");
  await panel.getByRole("button", { name: "移除 example.org" }).click();
  await expect.poll(async () => (await (await request.get("/__e2e/host-calls")).json()) as unknown[]).toEqual([{ host: "build-box", path: "/api/follow/drop", body: { kind: "domain", value: "example.org" } }]);
});

test("對外網路經 manager：列出還連不到的，允許後只給那一台", async ({ page, request }) => {
  await request.get(following({ outside: ["git.corp.example:22"] }, ["a.example.org"]));
  await login(page);
  await page.goto("/#/system");
  await page.getByRole("button", { name: "其他主機" }).click();
  const panel = page.locator(".blade");
  await expect(panel).toContainText("對外網路經 manager");
  await expect(panel).toContainText("1 個網站還連不到");
  await panel.getByRole("button", { name: "允許 build-box 連 git.corp.example:22" }).click();
  await expect(panel.getByRole("button", { name: "移除 build-box 連 git.corp.example:22" })).toBeVisible();
  await expect(panel).not.toContainText("還連不到");
  await panel.getByRole("button", { name: "移除 build-box 連 a.example.org" }).click();
  await expect(panel.getByRole("button", { name: "移除 build-box 連 a.example.org" })).toHaveCount(0);
});

test("這台的設定跟著別台：設定頁只能看", async ({ page, request }) => {
  await request.get(`/__e2e/restart?set=${encodeURIComponent(JSON.stringify({ follows: "mac" }))}`);
  await login(page);
  await page.goto("/#/agents");
  await expect(page.locator(".host-note")).toContainText("設定跟著 mac");
  await expect(page.getByRole("button", { name: "新增 Agent" })).toBeDisabled();
  await page.goto("/#/environments/default?section=secrets");
  await expect(page.getByRole("button", { name: "新增 Secret" })).toBeDisabled();
});

test("在合在一起的頁新增任務：選了主機就在那一台建立", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box,old-mac:failed");
  await login(page);
  await page.goto("/#/tasks");
  await page.getByRole("button", { name: "新增", exact: true }).click();
  const dlg = page.getByRole("dialog");
  await dlg.getByRole("combobox", { name: "主機" }).click();
  await page.getByRole("option", { name: "build-box" }).click();
  await dlg.getByLabel("標題").fill("在那台做");
  await dlg.locator("button[type=submit]").click();
  await expect.poll(async () => (await (await request.get("/__e2e/host-calls")).json()) as unknown[]).toEqual([{ host: "build-box", path: "/api/tasks", body: expect.objectContaining({ title: "在那台做" }) }]);
});

test("在其他主機的對話：送訊息、附檔案、回答權限詢問都送到那一台", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  const { main } = (await (await request.get("/__e2e/coordinator")).json()) as { main: string };
  await login(page);
  const local: string[] = [];
  page.on("request", (r) => {
    const { pathname: path, search } = new URL(r.url());
    // 導覽、首頁與待辦照常讀這台的清單；讀某一個對話、寫入都不行
    if (path + search === "/api/chats/artifacts?id=&artifact=") return;
    if (path.startsWith("/api/chats/") || (r.method() === "POST" && path !== "/api/stream" && !path.startsWith("/api/h/"))) local.push(`${r.method()} ${path}`);
  });
  await page.goto(`/#/h/build-box/chats/${main}`);
  await expect(page.locator(".ch-head .host-tag-n")).toHaveText("build-box");
  const box = page.locator("form.cmp textarea").first();
  await page.locator("form.cmp input[type=file]").first().setInputFiles([{ name: "log.txt", mimeType: "text/plain", buffer: Buffer.from("x") }]);
  await box.fill("繼續");
  await box.press("Enter");
  const calls = async () => ((await (await request.get("/__e2e/host-calls")).json()) as { host: string; path: string }[]).map((c) => c.path);
  await expect.poll(calls).toContain("/api/chats/upload");
  // Thread 的權限詢問：在那一台回答
  const waiting = page.locator("a.co-card").filter({ hasText: "等你" }).first();
  await expect(waiting).toHaveAttribute("href", new RegExp(`^#/h/build-box/chats/${main}\\?side=`));
  await waiting.click();
  await page.locator("#ch-side").getByRole("button", { name: /^允許/ }).first().click();
  await expect.poll(calls).toContain("/api/chats/permit");
  expect(local).toEqual([]);
});

test("其他主機的轉送：網址是這台電腦的 port，可以更換；永久轉送只能在那一台改", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/h/build-box/environments");
  const row = page.getByRole("table", { name: "web 的轉送" }).locator("tbody tr").first();
  await expect(row.getByRole("link")).toHaveAttribute("href", "http://127.0.0.1:8081");
  await expect(row.getByRole("button", { name: "停止轉送 8080" })).toBeDisabled();
  const change = row.getByRole("button", { name: "更換 8080 在 manager 的 port" });
  await change.click();
  const dlg = page.getByRole("dialog");
  await dlg.getByLabel("manager 的 port").fill("9999");
  await dlg.getByRole("button", { name: "儲存" }).click();
  await expect(dlg.getByText("manager 的 port 9999 已被占用")).toBeVisible();
  await dlg.getByLabel("manager 的 port").fill("9000");
  await dlg.getByRole("button", { name: "儲存" }).click();
  await expect(dlg).toBeHidden();
  await expect(row.getByRole("link")).toHaveAttribute("href", "http://127.0.0.1:9000");
  // 設定頁唯讀，但暫時轉送可以：送到那一台
  await page.getByRole("button", { name: "轉送 default 的 5173" }).click();
  await expect(page.getByRole("menuitem", { name: "永久轉送 default 的 5173" })).toBeDisabled();
  await page.getByRole("menuitem", { name: "暫時轉送 default 的 5173" }).click();
  await dlg.getByRole("button", { name: "確認轉送" }).click();
  await expect(page.locator("#toasts")).toContainText("已轉送，網址在「轉送」");
  const calls = (await (await request.get("/__e2e/host-calls")).json()) as { host: string; path: string }[];
  expect(calls.map((c) => `${c.host} ${c.path}`)).toEqual([" /api/hosts/port", "build-box /api/forwards/start"]);
});

test("主對話在其他主機開的 Thread：列在面板，右分割與封存都在那一台", async ({ page, request }) => {
  const { main } = (await (await request.get("/__e2e/coordinator")).json()) as { main: string };
  await request.get("/__e2e/hosts?set=build-box&far=1");
  await login(page);
  await page.goto(`/#/chats/${main}`);
  const board = page.getByRole("complementary", { name: "Thread" });
  const card = board.getByRole("listitem").filter({ hasText: "在 build-box 跑整合測試" });
  await expect(card.locator(".host-tag-n")).toHaveText("build-box");
  await card.getByRole("link").first().click();
  await expect(page).toHaveURL(/\?side=build-box\/30000000-0000-4000-8000-000000000001$/);
  const side = page.locator("#ch-side");
  await expect(side.getByRole("heading", { name: "在 build-box 跑整合測試" })).toBeVisible();
  await expect(side.locator(".host-tag-n").first()).toHaveText("build-box");
  // 即時更新也讀那一台的：向這台電腦要會是「找不到對話」
  await page.waitForTimeout(500);
  await expect(page.locator("#toasts .toast")).toHaveCount(0);
  await side.getByRole("button", { name: "停止" }).click();
  await expect.poll(async () => ((await (await request.get("/__e2e/host-calls")).json()) as { host: string; path: string }[]).map((c) => `${c.host} ${c.path}`)).toEqual(["build-box /api/chats/stop"]);
  // 整頁：回得到這台電腦的主對話
  await page.goto("/#/h/build-box/chats/30000000-0000-4000-8000-000000000001");
  await page.getByRole("link", { name: "主對話" }).click();
  await expect(page).toHaveURL(/#\/chats\/[0-9a-f-]{36}$/);
});

test("對話中的「開了 Thread」點得開其他主機的那一段；清單讀不到時也可以", async ({ page, request }) => {
  const { main } = (await (await request.get("/__e2e/coordinator")).json()) as { main: string };
  for (const broken of ["", "&broken=/api/chats/threads"]) {
    await request.get(`/__e2e/hosts?set=build-box&far=1${broken}`);
    if (broken === "") await login(page);
    await page.goto(`/#/chats/${main}`);
    await page.reload();
    const link = page.locator(".ch-body").getByRole("link", { name: broken === "" ? "在 build-box 跑整合測試" : /開了 Thread.*build-box|加入的主機/ });
    await link.click();
    await expect(page).toHaveURL(/\?side=build-box\/30000000-0000-4000-8000-000000000001$/);
    await expect(page.locator("#ch-side").getByRole("heading", { name: "在 build-box 跑整合測試" })).toBeVisible();
    await page.getByRole("link", { name: "全部 Thread" }).click();
    if (broken !== "") await expect(page.locator(".co-board .pnote")).toContainText("讀不到 build-box，看不到它的 Thread");
  }
  // 那台已經不在清單：照樣點得開，並說明原因
  await request.get("/__e2e/hosts?set=&far=1");
  await page.reload();
  await page.locator(".ch-body").locator('a[href*="30000000-0000-4000-8000-000000000001"]').click();
  await expect(page.locator("#ch-side")).toBeVisible();
});

test("可指揮的 Agent 可以選其他主機的；「全部」不包含它們", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/agents/main?section=modes");
  const scope = page.getByRole("group", { name: "其他 Agent" });
  await scope.getByRole("button", { name: "全部" }).click();
  const far = page.getByRole("group", { name: "可指揮的其他主機的 Agent" });
  await far.getByText("reviewer").click();
  const saved = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await page.getByRole("button", { name: "儲存" }).click();
  await expect(page.getByRole("dialog")).toContainText("可指揮 build-box:reviewer");
  await page.getByRole("dialog").getByRole("button", { name: /^(儲存|放寬)/ }).click();
  expect((await saved).postDataJSON()).toMatchObject({ coordinates: ["*", "build-box:reviewer"] });
});

test("流程的步驟可以選其他主機的 Agent，對話在那一台開啟", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  await page.goto("/#/flows/1");
  await page.locator(".fl-node").filter({ hasText: "實作" }).click();
  const who = page.getByRole("group", { name: "由誰做" });
  await who.getByRole("checkbox", { name: /^reviewer.*build-box$/ }).check();
  const saved = page.waitForRequest((r) => r.url().endsWith("/api/flows/save"));
  await page.getByRole("button", { name: "儲存流程" }).click();
  const def = (await saved).postDataJSON() as { def: { nodes: { id: string; agents: string[] }[] } };
  expect(def.def.nodes.find((n) => n.id === "dev")!.agents).toContain("build-box:reviewer");
  // 執行中的步驟
  await page.getByRole("button", { name: "執行" }).click();
  await page.getByRole("dialog").getByLabel("任務").fill("修登入");
  await page.getByRole("dialog").getByRole("button", { name: "開始" }).click();
  await expect(page).toHaveURL(/#\/flows\/run-\d+$/);
  await request.get("/__e2e/flow-live?far=build-box&off=1");
  await page.reload();
  await page.locator(".fl-node").filter({ hasText: "實作" }).click();
  const seat = page.locator(".fl-seat").first();
  await expect(page.locator(".fl-step").first()).toContainText("等主機連上");
  await expect(seat.locator(".host-tag-n")).toHaveText("build-box");
  await seat.getByRole("link").click();
  await expect(page).toHaveURL(/#\/h\/build-box\/chats\/30000000-0000-4000-8000-000000000001$/);
  await request.get("/__e2e/flow-gone");
});

test("大廳不分主機：各台的話題在同一個清單並標出主機，回覆與允許送到那一台", async ({ page, request }) => {
  await request.get("/__e2e/lobby");
  await request.get("/__e2e/hosts?set=build-box&on=lobby.enabled");
  await login(page);
  await page.goto("/#/lobby");
  const topics = page.locator(".lbtp").filter({ hasText: "清掉 30 天前" });
  await expect(topics).toHaveCount(2);
  await expect(page.locator(".host-pick")).toHaveCount(0);
  const there = topics.filter({ has: page.locator(".lb-me .host-tag") });
  await expect(there).toHaveCount(1);
  await expect(there.locator(".lb-me .host-tag-n")).toHaveText("build-box");
  await there.getByRole("button", { name: "允許", exact: true }).click();
  await expect.poll(async () => (await calls(request)).map((c) => `${c.host} ${c.path}`)).toEqual(["build-box /api/chats/permit"]);
  await there.getByRole("button", { name: "回覆 reviewer" }).click();
  const reply = there.getByRole("textbox", { name: "回覆" });
  // 選單只有那台自己的 Agent
  await reply.pressSequentially("@rev");
  await expect(page.getByRole("option")).toHaveCount(1);
  await reply.press("Escape");
  await reply.fill("改成 60 天");
  await reply.press("Enter");
  await expect.poll(async () => (await calls(request)).map((c) => [c.host, c.path, c.body.topic, c.body.agents])).toContainEqual(["build-box", "/api/lobby/send", 6, ["reviewer"]]);
  expect(await (await request.get("/__e2e/lobby?calls=1")).json()).toEqual([]);
  await there.getByRole("link", { name: "看過程" }).click();
  await expect(page).toHaveURL(/#\/lobby\?side=build-box\/50000000-/);
  await expect(page.locator("#ch-side .host-tag-n").first()).toHaveText("build-box");
  // 新話題一律在這台
  const box = page.getByRole("textbox", { name: "新話題" });
  await box.pressSequentially("@main");
  await expect(page.getByRole("option").first()).toContainText("main");
  await box.press("Enter");
  await box.pressSequentially("看一下");
  await box.press("Enter");
  await expect.poll(async () => ((await (await request.get("/__e2e/lobby?calls=1")).json()) as unknown[]).length).toBe(1);
});

test("大廳：這台沒開啟、那一台開著時，選單連到那一台，說的話送到那一台", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box&on=lobby.enabled");
  await login(page);
  await page.goto("/#/lobby");
  await expect(page.getByText("大廳沒有開啟")).toBeVisible();
  await page.getByRole("navigation", { name: "主要" }).getByRole("link", { name: "大廳" }).click();
  await expect(page).toHaveURL(/#\/h\/build-box\/lobby$/);
  const box = page.getByRole("textbox", { name: "新話題" });
  await box.pressSequentially("@rev");
  await expect(page.getByRole("option")).toHaveCount(1);
  await box.press("Enter");
  await box.pressSequentially("看一下");
  await box.press("Enter");
  const calls = async () => ((await (await request.get("/__e2e/host-calls")).json()) as { host: string; path: string }[]).map((c) => `${c.host} ${c.path}`);
  await expect.poll(calls).toEqual(["build-box /api/lobby/send"]);
  expect(await (await request.get("/__e2e/lobby?calls=1")).json()).toEqual([]);
});

test("新增對話先選設定的 Agent，也可以是其他主機的；連不上時選這台的第一個", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=build-box");
  await login(page);
  const set = async (label: string) => {
    await page.goto("/#/settings/webui");
    const pick = page.getByRole("combobox", { name: "新增對話先選的 Agent" });
    await pick.click();
    await page.getByRole("option", { name: label, exact: true }).click();
    await page.getByRole("button", { name: "儲存", exact: true }).click();
    await expect(page.getByText("已儲存")).toBeVisible();
  };
  const agent = page.locator(".ch-hello");
  await page.goto("/#/chats/new");
  await expect(agent).toContainText("main");

  await set("reviewer");
  await page.goto("/#/chats/new");
  await expect(agent).toContainText("要 reviewer 做什麼");
  // 指定的 Agent 優先
  await page.goto("/#/chats/new?agent=main");
  await expect(agent).toContainText("要 main 做什麼");

  await set("build-box:reviewer");
  await page.goto("/#/chats/new");
  await expect(page).toHaveURL(/#\/h\/build-box\/chats\/new$/);
  await expect(agent).toContainText("要 reviewer 做什麼");
  // 改選 manager：不再換過去；寫到一半的留在這裡
  await page.locator(".host-pick-composer").getByRole("combobox", { name: "主機" }).click();
  await page.getByRole("option", { name: "manager" }).click();
  await expect(page).toHaveURL(/#\/chats\/new$/);
  await expect(agent).toContainText("要 main 做什麼");
  await page.getByRole("textbox", { name: "第一句" }).fill("寫到一半");
  await page.goto("/#/tasks");
  await page.goto("/#/chats/new");
  await expect(page.getByRole("textbox", { name: "第一句" })).toHaveValue("寫到一半");
  await page.getByRole("textbox", { name: "第一句" }).fill("");

  await page.goto("/#/tasks");
  await request.get("/__e2e/hosts?set=build-box:failed");
  await page.goto("/#/chats/new");
  await expect(agent).toContainText("要 main 做什麼");
  await expect(page).toHaveURL(/#\/chats\/new$/);
});

test("對話中等主機連上的工作可以取消；標出來自哪一台的大廳", async ({ page, request }) => {
  const lead = "00000000-0000-4000-8000-000000000001";
  await request.get("/__e2e/coordinator");
  await login(page);
  const set = (v: object) => request.get(`/__e2e/far-work?chat=${lead}&set=${encodeURIComponent(JSON.stringify(v))}`);
  await set({ unsent: [{ id: 7, host: "vm2", agent: "dev", text: "跑測試" }] });
  await page.goto(`/#/chats/${lead}`);
  const work = page.getByRole("list", { name: "等主機連上的工作" });
  await expect(work).toContainText("等 vm2 連上");
  await expect(work).toContainText("dev 跑測試");
  await work.getByRole("button", { name: /取消/ }).click();
  await expect(work).toHaveCount(0);
  await set({ lobby_host: "manager" });
  await expect(page.getByText("來自 manager 的大廳")).toBeVisible();
});

test("系統頁列出分享中的 server，可以停止", async ({ page, request }) => {
  await login(page);
  const at = Date.now() + 3_600_000;
  const list = [{ id: "0a".repeat(16), from: "main", to: "vm:dev", environment: "default", port: 3000, local: 41000, expires_ms: at }];
  await request.get(`/__e2e/servers?set=${encodeURIComponent(JSON.stringify(list))}`);
  await page.goto("/#/system");
  await page.getByRole("button", { name: "其他主機" }).click();
  const panel = page.locator(".blade");
  await expect(panel).toContainText("main 的 port 3000 給 vm:dev");
  await panel.getByRole("button", { name: "停止分享 main 的 port 3000" }).click();
  await expect(panel.locator(".hosts-servers")).toHaveCount(0);
});
