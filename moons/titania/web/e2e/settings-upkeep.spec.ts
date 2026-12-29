// 設定的私有 registry、待辦的設定遷移與 Agent 頁的負責的 Repository 的 E2E。
// 假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Page } from "@playwright/test";
import { settle, track } from "./settle";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

/** CSP 違規、頁面錯誤、style 屬性；測試刻意觸發的 400、409 以外不可有 console 錯誤 */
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

interface Upkeep {
  added: Record<string, unknown>[];
  removedRepos: { agent: string; path: string }[];
  applied: string[];
}

test.beforeEach(async ({ page, request }) => {
  await request.get("/__e2e/reset");
  track(page);
});

test.afterAll(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("私有 registry：清單、新增前確認 (連線、順序、明文 http)、檢查、憑證不回傳", async ({ page, request }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/settings/registries");
  const rows = page.locator("table.up-t tbody tr:not(.up-g)");
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(0)).toContainText("nexus");
  await expect(rows.nth(0)).toContainText("憑證已設定");
  await expect(rows.nth(0)).toContainText("私有 CA");
  // NuGet 只有預設的 public：不能移動、移除
  await expect(rows.nth(2).getByRole("button", { name: "移除 NuGet 的 public" })).toBeDisabled();

  await page.getByRole("button", { name: "新增", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "新增私有 registry" });
  // 每個欄位旁都有說明
  for (const l of ["生態系", "名稱", "網址", "認證", "CA"]) await expect(dialog.getByRole("button", { name: `${l}的說明` })).toBeVisible();
  await expect(dialog.getByRole("button", { name: "允許 http 的說明" })).toBeVisible();

  // 格式不對：不送出
  await dialog.getByLabel("名稱", { exact: true }).fill("public");
  await dialog.getByLabel("網址", { exact: true }).fill("http://feed.example.internal/index.json");
  await dialog.getByRole("button", { name: "新增" }).click();
  await expect(dialog).toContainText("public 是公有 registry 的名稱");
  await expect(dialog).toContainText("http 要勾選「允許 http」");

  await choose(page, "生態系", "NuGet");
  await choose(page, "認證", "Basic");
  await dialog.getByLabel("名稱", { exact: true }).fill("feed");
  await dialog.getByLabel("憑證", { exact: true }).fill("userpass");
  await dialog.getByLabel("CA", { exact: true }).fill("-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n");
  await dialog.getByRole("checkbox", { name: "允許 http" }).check();
  await expect(dialog).toContainText("憑證以明文傳送");
  await dialog.getByRole("button", { name: "新增" }).click();
  await expect(dialog).toContainText("格式為 帳號:密碼");
  await dialog.getByLabel("憑證", { exact: true }).fill("ci:s3cret");
  await dialog.getByRole("button", { name: "新增" }).click();

  // 先確認：取消時不送出
  const confirm = page.getByRole("dialog", { name: "確認新增 registry" });
  await expect(confirm).toContainText("Portia 會連到 http://feed.example.internal/index.json");
  await expect(confirm).toContainText("排在 NuGet 的公有 registry 與其他 registry 之前");
  await expect(confirm).toContainText("http 明文");
  await expect(confirm).toContainText("registry-feed");
  await confirm.getByRole("button", { name: "取消" }).click();
  expect(((await (await request.get("/__e2e/upkeep")).json()) as Upkeep).added).toEqual([]);

  await dialog.getByRole("button", { name: "新增" }).click();
  await confirm.getByRole("button", { name: "確認新增" }).click();
  await expect(dialog).toBeHidden();
  await expect(rows).toHaveCount(4);
  const feed = rows.filter({ hasText: "feed" });
  await expect(feed).toContainText("1");
  await expect(feed).toContainText("憑證已設定");
  await expect(feed).toContainText("http");
  await expect(page.locator("main")).not.toContainText("s3cret");
  const added = ((await (await request.get("/__e2e/upkeep")).json()) as Upkeep).added;
  expect(added).toEqual([{ ecosystem: "nuget", name: "feed", url: "http://feed.example.internal/index.json", auth: "basic", credential: "[set]", ca: "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n", allow_http: true }]);

  // 再開對話框：上一次的憑證不留
  await page.getByRole("button", { name: "新增", exact: true }).click();
  await expect(dialog.getByLabel("名稱", { exact: true })).toHaveValue("");
  // 速率限制 (core 回 409)：顯示錯誤
  await dialog.getByLabel("名稱", { exact: true }).fill("limited");
  await dialog.getByLabel("網址", { exact: true }).fill("https://limited.example.internal/npm");
  await dialog.getByRole("button", { name: "新增" }).click();
  await confirm.getByRole("button", { name: "確認新增" }).click();
  await expect(dialog).toContainText("too many upstream changes");
  await dialog.getByRole("button", { name: "取消" }).click();
  await settle(page);
  await done();
});

test("私有 registry：public 排到私有之前、移除私有前確認", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/settings/registries");
  const rows = page.locator("table.up-t tbody tr:not(.up-g)");
  await expect(rows).toHaveCount(3);
  // public 上移到 nexus 之前：確認
  await page.getByRole("button", { name: "上移 npm 的 public" }).click();
  const order = page.getByRole("dialog", { name: "公有 registry 排到私有之前" });
  await expect(order).toContainText("public → nexus");
  await expect(order).toContainText("別人可在公有 registry 註冊");
  await order.getByRole("button", { name: "取消" }).click();
  await expect(rows.nth(0)).toContainText("nexus");
  await page.getByRole("button", { name: "上移 npm 的 public" }).click();
  await order.getByRole("button", { name: "確認調整順序" }).click();
  await expect(rows.nth(0)).toContainText("public");
  // 改回來 (收緊)：不必確認
  await page.getByRole("button", { name: "上移 npm 的 nexus" }).click();
  await expect(rows.nth(0)).toContainText("nexus");
  await expect(page.getByRole("dialog")).toHaveCount(0);

  await page.getByRole("button", { name: "移除 npm 的 nexus" }).click();
  const remove = page.getByRole("dialog", { name: "移除 registry" });
  await expect(remove).toContainText("它的套件名稱改由公有 registry 解析");
  await expect(remove).toContainText("registry-nexus");
  await remove.getByRole("button", { name: "確認移除" }).click();
  await expect(rows.filter({ hasText: "nexus" })).toHaveCount(0);
  await settle(page);
  await done();
});

test("私有 registry：轉向公有時查下一個，預設關閉、開啟前說明風險、關閉不必確認", async ({ page, request }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/settings/registries");
  const rows = page.locator("table.up-t tbody tr:not(.up-g)");
  await expect(rows).toHaveCount(3);
  const box = page.getByRole("checkbox", { name: "npm 的 nexus 轉向公有時查下一個" });
  await expect(box).not.toBeChecked();
  // 公有 registry 沒有這個選項
  await expect(rows.nth(1).getByRole("checkbox")).toHaveCount(0);
  await page.getByRole("button", { name: "選項的說明" }).focus();
  await expect(page.locator(".tip-layer")).toContainText("同名套件");

  await box.click();
  const ask = page.getByRole("dialog", { name: "轉向公有 registry 時查下一個" });
  await expect(ask).toContainText("同名套件會頂替它");
  await ask.getByRole("button", { name: "取消" }).click();
  await expect(box).not.toBeChecked();
  await box.click();
  await ask.getByRole("button", { name: "確認開啟" }).click();
  await expect(box).toBeChecked();
  await page.reload();
  await expect(box).toBeChecked();
  await box.click();
  await expect(box).not.toBeChecked();
  await expect(page.getByRole("dialog")).toHaveCount(0);

  // 新增時開啟：確認對話框寫明風險
  await page.getByRole("button", { name: "新增", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "新增私有 registry" });
  await dialog.getByLabel("名稱", { exact: true }).fill("gitlab");
  await dialog.getByLabel("網址", { exact: true }).fill("https://gitlab.example.internal/npm/");
  await dialog.getByRole("checkbox", { name: "轉向公有時查下一個" }).check();
  await dialog.getByRole("button", { name: "新增" }).click();
  const confirm = page.getByRole("dialog", { name: "確認新增 registry" });
  await expect(confirm).toContainText("同名套件會頂替它");
  await confirm.getByRole("button", { name: "確認新增" }).click();
  await expect(page.getByRole("checkbox", { name: "npm 的 gitlab 轉向公有時查下一個" })).toBeChecked();
  const added = ((await (await request.get("/__e2e/upkeep")).json()) as Upkeep).added;
  expect(added).toEqual([{ ecosystem: "npm", name: "gitlab", url: "https://gitlab.example.internal/npm/", auth: "none", public_redirect: "next" }]);
  await settle(page);
  await done();
});

test("Agent 頁的負責的 Repository：只列這個 Agent 的、有說明，刪除前確認，以清單上的路徑原樣送出", async ({ page, request }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/agents/reviewer?section=repos");
  const sec = page.getByRole("region", { name: "負責的 Repository" });
  await sec.getByRole("button", { name: "負責的 Repository 的說明" }).focus();
  await expect(page.locator(".tip-layer")).toContainText("只能 push 這裡列出的 repo");
  const rows = sec.locator("table.grid tbody tr");
  await expect(rows).toHaveCount(1);
  await expect(rows.nth(0)).not.toContainText("gitlab/group/app/1/repo");
  await rows.nth(0).getByRole("button", { name: /^刪除 gitlab\/group\/app\/2\/repo/ }).click();
  const dialog = page.getByRole("dialog", { name: "刪除 repo 登記" });
  await expect(dialog).toContainText("gitlab/group/app/2/repo");
  await expect(dialog).toContainText("只刪登記，不刪 workspace 的檔案");
  await expect(dialog).toContainText("這個路徑不能 push，直到 Agent 再次登記");
  await dialog.getByRole("button", { name: "取消" }).click();
  expect(((await (await request.get("/__e2e/upkeep")).json()) as Upkeep).removedRepos).toEqual([]);

  await rows.nth(0).getByRole("button", { name: /^刪除 gitlab\/group\/app\/2\/repo/ }).click();
  await dialog.getByRole("button", { name: "刪除登記" }).click();
  await expect(rows).toHaveCount(1);
  await expect(sec).toContainText("沒有");
  expect(((await (await request.get("/__e2e/upkeep")).json()) as Upkeep).removedRepos).toEqual([{ agent: "reviewer", path: "gitlab/group/app/2/repo" }]);
  await settle(page);
  await done();
});

test("設定遷移：在待辦顯示名稱 (不能略過)，套用前確認放寬的項目 (隱藏字元可見)，之後提示 uran start；設定頁不再顯示", async ({ page, request }) => {
  const done = await guard(page);
  await login(page);
  const panel = page.locator("main");
  const row = panel.getByRole("region", { name: "審核", exact: true }).locator(".al-list li").filter({ hasText: "設定遷移等你套用" });
  await page.goto("/#/approvals");
  await expect(panel.getByRole("article").first()).toBeVisible();
  await expect(row).toHaveCount(0);
  await request.get("/__e2e/migration");
  await page.goto("/#/settings/network");
  await expect(page.locator(".side-main .callout")).toHaveCount(0);
  await page.goto("/#/approvals?show=all");
  await expect(row).toContainText("設定遷移等你套用：2026120101_gitlab_scope");
  await expect(row.getByRole("button", { name: /^略過/ })).toHaveCount(0);

  // 等待追認時其他寫入被拒絕 (409)：照常顯示錯誤
  await page.goto("/#/settings/registries");
  await page.getByRole("button", { name: "移除 npm 的 nexus" }).click();
  await page.getByRole("dialog", { name: "移除 registry" }).getByRole("button", { name: "確認移除" }).click();
  await expect(page.locator("#toasts")).toContainText("a settings migration is waiting for confirmation");

  await page.goto("/#/approvals?show=all");
  await row.getByRole("button", { name: "套用" }).click();
  const dialog = page.getByRole("dialog", { name: "套用設定遷移" });
  await expect(dialog).toContainText("gitlab.trusted_users: 空白改為所有成員�");
  await expect(dialog).not.toContainText(String.fromCodePoint(0x202e));
  await expect(dialog).toContainText("package.learn: 開放 PyPI");
  await expect(dialog).toContainText("下次 uran start");
  await dialog.getByRole("button", { name: "取消" }).click();
  // 對話框關閉後待辦仍開著
  await expect(row).toBeVisible();
  expect(((await (await request.get("/__e2e/upkeep")).json()) as Upkeep).applied).toEqual([]);

  await row.getByRole("button", { name: "套用" }).click();
  await dialog.getByRole("button", { name: "套用" }).click();
  await expect(page.locator("#toasts")).toContainText("已寫入設定；套用後才會生效");
  await expect(row).toHaveCount(0);
  await expect(panel).toContainText("有設定還沒套用");
  expect(((await (await request.get("/__e2e/upkeep")).json()) as Upkeep).applied).toEqual(["2026120101_gitlab_scope"]);
  await settle(page);
  await done();
});

test("網路白名單：暫停留在清單上，恢復前確認；Claude Code 必要的網域不能暫停", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/settings/network");
  const row = (d: string) => page.locator("table.grid tbody tr").filter({ hasText: d });
  await expect(row("api.anthropic.com").getByRole("button", { name: /^暫停/ })).toHaveCount(0);
  const crates = row(".static.crates.io");
  await crates.getByRole("button", { name: "暫停 .static.crates.io" }).click();
  await expect(crates).toContainText("已暫停");
  await crates.getByRole("button", { name: "恢復 .static.crates.io" }).click();
  const dialog = page.getByRole("dialog", { name: "恢復網域" });
  await expect(dialog).toContainText("恢復 .static.crates.io？");
  await dialog.getByRole("button", { name: "取消" }).click();
  await expect(crates).toContainText("已暫停");
  await crates.getByRole("button", { name: "恢復 .static.crates.io" }).click();
  await page.getByRole("dialog", { name: "恢復網域" }).getByRole("button", { name: "恢復" }).click();
  await expect(crates).toContainText("允許");
  await expect(crates.getByRole("button", { name: "暫停 .static.crates.io" })).toBeVisible();
  await done();
});

test("網路與套件白名單：勾選後一起暫停、恢復，一次送出", async ({ page, request }) => {
  const done = await guard(page);
  await login(page);
  const sent = async () => (await (await request.get("/__e2e/pauses")).json()) as unknown[];
  const post = (path: string, body: unknown) => page.evaluate(([p, b]) => fetch(p as string, { method: "POST", headers: { "Content-Type": "application/json", "X-Uran-CSRF": localStorage.getItem("uran.csrf")! }, body: JSON.stringify(b) }).then((r) => r.status), [path, body] as const);
  for (const domain of ["a.batch.example", "b.batch.example", "10.9.8.7:5432"]) expect(await post("/api/settings/network", { domain, include_subdomains: false })).toBe(200);
  for (const name of ["batch-a", "batch-b"]) expect(await post("/api/settings/packages", { ecosystem: "npm", name })).toBe(200);

  await page.goto("/#/settings/network");
  const bar = page.getByRole("toolbar", { name: "操作" });
  const [pause, resume] = [bar.getByRole("button", { name: "暫停" }), bar.getByRole("button", { name: "恢復" })];
  const row = (t: string) => page.locator("table.grid tbody tr").filter({ hasText: t });
  const pick = (t: string) => page.getByRole("checkbox", { name: `選取 ${t}`, exact: true }).check();
  await expect(pause).toBeDisabled();
  let before = (await sent()).length;
  await pick("a.batch.example");
  await pick("b.batch.example");
  await expect(resume).toBeDisabled();
  await pause.click();
  await expect(page.locator("#toasts")).toContainText("已暫停 2 個網域");
  await expect(row("a.batch.example")).toContainText("已暫停");
  expect((await sent()).slice(before)).toEqual([{ domains: ["a.batch.example", "b.batch.example"], paused: true }]);

  // 混著選：恢復只處理暫停的，先列出來確認；暫停只處理其他的，會切斷連線時先說明
  await pick("a.batch.example");
  await pick("b.batch.example");
  await pick("10.9.8.7:5432");
  await resume.click();
  const back = page.getByRole("dialog", { name: "恢復網域" });
  await expect(back).toContainText("恢復 2 個網域？");
  await expect(back.getByRole("listitem")).toHaveText(["a.batch.example", "b.batch.example"]);
  await back.getByRole("button", { name: "取消" }).click();
  await pause.click();
  const cut = page.getByRole("dialog", { name: "暫停網域" });
  await expect(cut).toContainText("暫停 10.9.8.7:5432？");
  await expect(cut).toContainText("立即切斷既有連線");
  await cut.getByRole("button", { name: "取消" }).click();
  await resume.click();
  await back.getByRole("button", { name: "恢復" }).click();
  await expect(row("a.batch.example")).toContainText("允許");

  await page.goto("/#/settings/packages");
  before = (await sent()).length;
  await page.getByPlaceholder("篩選名稱").fill("batch-");
  await pick("batch-a");
  await pick("batch-b");
  await pause.click();
  await expect(page.locator("#toasts")).toContainText("已暫停 2 個套件");
  await expect(row("batch-a")).toContainText("已暫停");
  // 單筆恢復也要確認
  await page.getByRole("button", { name: "恢復 npm batch-a" }).click();
  await page.getByRole("dialog", { name: "恢復套件" }).getByRole("button", { name: "恢復" }).click();
  await expect(row("batch-a")).toContainText("允許");
  expect((await sent()).slice(before)).toEqual([
    { packages: ["batch-a", "batch-b"].map((name) => ({ ecosystem: "npm", name })), paused: true },
    { packages: [{ ecosystem: "npm", name: "batch-a" }], paused: false },
  ]);
  await done();
});

test("設定：編輯期間在別處改過同一個設定時，儲存前列出兩邊的值", async ({ page, request }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/settings/webui");
  const idle = page.getByLabel("閒置登出 (分鐘)", { exact: true });
  await expect(idle).not.toHaveValue("");
  await idle.fill("45");
  await request.get(`/__e2e/config?key=web.idle_minutes&value=${encodeURIComponent("20")}`);
  const save = page.locator(".savebar").getByRole("button", { name: "儲存" });
  await save.click();
  const ask = page.getByRole("dialog", { name: "蓋掉別處的修改" });
  await expect(ask).toContainText("閒置登出 (分鐘)");
  await expect(ask.locator(".clash-v")).toHaveText(["20", "45"]);
  // 取消：草稿保留，再按還是會問 (不會因為重讀過就當成看過)
  await ask.getByRole("button", { name: "取消" }).click();
  await expect(idle).toHaveValue("45");
  await save.click();
  await expect(ask).toBeVisible();
  await ask.getByRole("button", { name: "蓋掉並儲存" }).click();
  await expect(page.getByRole("status")).toContainText("已儲存");
  await expect(idle).toHaveValue("45");
  await expect(save).toBeDisabled();
  await page.reload();
  await expect(idle).toHaveValue("45");
  await done();
});
