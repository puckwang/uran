// 可開關的功能 (docs/configuration.md「功能」)：關著時不顯示頁面與入口，在「設定 → 功能」開啟後才出現。

import { expect, test, type Page } from "@playwright/test";

const CHAT = "20000000-0000-4000-8000-000000000003";

test.use({ actionTimeout: 5000 });
test.beforeEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});
test.afterAll(async ({ request }) => {
  await request.get("/__e2e/reset");
});

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

const nav = (page: Page) => page.getByRole("navigation", { name: "主要" });
const menu = (page: Page) => page.getByRole("navigation", { name: "設定" });

/** 在「設定 → 功能」切換後儲存 */
async function toggle(page: Page, ...names: string[]) {
  await page.goto("/#/settings/features");
  for (const n of names) await page.getByRole("switch", { name: n, exact: true }).click();
  const save = page.locator(".savebar").getByRole("button", { name: "儲存" });
  const sent = page.waitForRequest((r) => r.url().endsWith("/api/settings/config") && r.method() === "POST");
  await save.click();
  await expect(save).toBeDisabled();
  await expect(page.locator(".savebar-n")).toHaveText("");
  return (await sent).postDataJSON() as { changes: { key: string; value: unknown }[] };
}

test("都關著：導覽、設定選單、總覽、對話、Agent 頁都沒有它們的入口；開啟後才出現", async ({ page, request }) => {
  await request.get("/__e2e/replies");
  await login(page);
  for (const n of ["流程", "排程", "GitLab"]) await expect(nav(page).getByRole("link", { name: n })).toBeVisible();
  const body = await toggle(page, "流程", "排程", "GitLab", "遠端控制");
  expect(body.changes).toEqual(["flows.enabled", "schedules.enabled", "gitlab.enabled", "agent.remote_control"].map((key) => ({ key, value: false })));
  // 存檔後立即更新，不用重新整理
  for (const n of ["流程", "排程", "GitLab"]) await expect(nav(page).getByRole("link", { name: n })).toHaveCount(0);
  await expect(nav(page).getByRole("link", { name: "任務" })).toBeVisible();
  for (const n of ["GitLab", "MR、Issue", "Push 與留言", "任務佇列", "GitHub", "資料庫"]) await expect(menu(page).getByRole("link", { name: n })).toHaveCount(0);

  await page.goto("/#/settings/permissions");
  await expect(page.getByRole("region", { name: "Bash 指令" })).toBeVisible();
  await expect(page.getByRole("region", { name: /GitLab|GitHub|留言清洗/ })).toHaveCount(0);

  await page.goto("/#/");
  await expect(page.locator(".wg section.w").first()).toBeVisible();
  await expect(page.locator(".wg").getByRole("region", { name: /GitLab|追蹤/ })).toHaveCount(0);
  await page.getByRole("button", { name: "自訂" }).click();
  await expect(page.getByRole("region", { name: "自訂總覽" }).getByRole("button", { name: /GitLab|追蹤/ })).toHaveCount(0);

  await page.goto(`/#/chats/${CHAT}`);
  const box = page.getByRole("textbox", { name: "下一句" });
  await expect(box).toBeVisible();
  await expect(page.locator(".ch-remote")).toHaveCount(0);
  let asked = 0;
  page.on("request", (r) => {
    if (r.url().endsWith("/api/flows")) asked++;
  });
  await box.fill("/");
  await page.waitForTimeout(300);
  expect(asked).toBe(0);
  await box.fill("");

  await page.goto("/#/agents/main?section=modes");
  await expect(page.getByRole("region", { name: "指揮" })).toBeVisible();
  await expect(page.getByRole("region", { name: "遠端控制" })).toHaveCount(0);
  await expect(page.getByRole("group", { name: "代你核准" }).getByRole("group", { name: "GitLab" })).toHaveCount(0);

  await page.goto("/#/tasks");
  await expect(page.getByRole("button", { name: "由 MR 或 Issue 建立" })).toHaveCount(0);

  await toggle(page, "流程");
  await expect(nav(page).getByRole("link", { name: "流程" })).toBeVisible();
  await expect(nav(page).getByRole("link", { name: "排程" })).toHaveCount(0);
});

test("直接開關著的頁面：說明沒有開啟，連到「設定 → 功能」，不讀它的資料；還沒結束的流程可以停止", async ({ page }) => {
  await login(page);
  await page.goto("/#/flows/1");
  await page.getByRole("button", { name: "執行" }).click();
  await page.getByRole("dialog").getByLabel("任務").fill("登入逾時改成 30 分鐘");
  await page.getByRole("dialog").getByRole("button", { name: "開始" }).click();
  await expect(page).toHaveURL(/#\/flows\/run-/);
  await toggle(page, "流程", "排程", "GitLab");
  await expect(nav(page).getByRole("link", { name: "流程" })).toHaveCount(0);
  const asked: string[] = [];
  page.on("request", (r) => asked.push(new URL(r.url()).pathname));
  for (const [hash, name] of [["#/flows/1", "流程"], ["#/schedules", "排程"], ["#/gitlab", "GitLab"]] as const) {
    await page.goto(`/${hash}`);
    await expect(page.locator("#main")).toContainText(`${name}沒有開啟`);
  }
  expect(asked.filter((p) => /^\/api\/(flows\/|gitlab)/.test(p))).toEqual([]);
  await page.goto("/#/flows");
  const runs = page.getByRole("region", { name: "還沒結束的執行" });
  await expect(runs).toContainText("登入逾時改成 30 分鐘");
  const stop = page.waitForRequest("**/api/flows/act");
  await runs.getByRole("button", { name: /^停止/ }).click();
  expect((await stop).postDataJSON().do).toEqual({ action: "stop" });
  await expect(runs).toHaveCount(0);
  await page.getByRole("link", { name: "到「設定 → 功能」開啟" }).click();
  await expect(page).toHaveURL(/#\/settings\/features$/);
});

test("GitHub：連線填好才能開；設定頁由「功能」連過去，沒開時頁面說明", async ({ page }) => {
  await login(page);
  await page.goto("/#/settings/features");
  await expect(page.getByRole("switch", { name: "GitHub" })).toBeDisabled();
  await expect(page.getByRole("switch", { name: "GitLab" })).toBeEnabled();
  await page.getByRole("link", { name: "先完成連線設定" }).click();
  await expect(page).toHaveURL(/#\/settings\/github$/);
  await expect(menu(page).getByRole("link", { name: "GitHub" })).toHaveAttribute("aria-current", "page");
  await expect(page.getByRole("region", { name: "狀態" })).toContainText("沒有開啟，連線填好後到 設定 → 功能 開啟");
  await page.goto("/#/settings/secrets");
  await expect(page.locator('input[name="gitlab-bot-token"]')).toBeVisible();
  await expect(page.locator('input[name="github-app-key"]')).toHaveCount(0);
});

test("預設開啟的開關：關掉瀏覽器畫面後選單沒有它；備份、專案地圖存得起來", async ({ page }) => {
  await login(page);
  const item = page.getByRole("menuitemcheckbox", { name: "瀏覽器畫面" });
  const open = async () => {
    await page.goto(`/#/chats/${CHAT}`);
    await page.getByRole("button", { name: "對話操作" }).click();
    await expect(page.getByRole("menuitemcheckbox", { name: "自動顯示圖片" })).toBeVisible();
  };
  await open();
  await expect(item).toBeVisible();
  const flip = async (section: string, names: string[]) => {
    await page.goto(`/#/settings/${section}`);
    for (const n of names) await page.getByRole("switch", { name: n, exact: true }).click();
    const sent = page.waitForRequest((r) => r.url().endsWith("/api/settings/config") && r.method() === "POST");
    await page.locator(".savebar").getByRole("button", { name: "儲存" }).click();
    return ((await sent).postDataJSON() as { changes: unknown[] }).changes;
  };
  expect(await flip("agent", ["瀏覽器畫面", "專案地圖"])).toEqual([
    { key: "agent.browser_view", value: false },
    { key: "agent.project_maps", value: false },
  ]);
  await expect(page.locator(".savebar-n")).toHaveText("");
  expect(await flip("general", ["自動備份"])).toEqual([{ key: "backup.enabled", value: false }]);
  await expect(page.locator(".savebar-n")).toHaveText("");
  expect(await flip("agent", ["套件快取放在虛擬機 (macOS)"])).toEqual([{ key: "agent.vm_cache", value: false }]);
  await open();
  await expect(item).toHaveCount(0);
});

test("Agent 頁：關掉自己調設定、提議改設定、起草 Issue、申請學習模式、uran 使用說明，只送改過的", async ({ page }) => {
  const sent: Record<string, unknown>[] = [];
  page.on("request", (r) => {
    if (r.url().endsWith("/api/agents/save")) sent.push(r.postDataJSON() as Record<string, unknown>);
  });
  await login(page);
  await page.goto("/#/agents/main?section=run");
  const form = page.getByRole("form", { name: "Agent 設定" });
  const all = ["自己調設定", "提議改設定", "起草 uran 的 Issue", "申請學習模式", "uran 使用說明"];
  for (const n of all) await expect(form.getByRole("switch", { name: n, exact: true })).toBeChecked();
  for (const n of all.slice(1)) await form.getByRole("switch", { name: n, exact: true }).click();
  await form.getByRole("button", { name: "儲存 Agent 設定" }).click();
  await expect(page.locator("#toasts")).toContainText("已儲存");
  expect(sent[0]).toMatchObject({ propose_setting: false, draft_issue: false, request_learn_mode: false, uran_skill: false });
  expect("tune_self" in sent[0]!).toBe(false);
});

test("Agent 頁：檔案改放虛擬機只送 files；沒有這個選擇的主機不顯示", async ({ page }) => {
  const sent: Record<string, unknown>[] = [];
  page.on("request", (r) => {
    if (r.url().endsWith("/api/agents/save")) sent.push(r.postDataJSON() as Record<string, unknown>);
  });
  await login(page);
  await page.goto("/#/agents/main");
  const form = page.getByRole("form", { name: "Agent 設定" });
  const seg = form.getByRole("group", { name: "檔案放在" });
  await expect(form).not.toContainText("刪除或重建虛擬機");
  await seg.getByRole("button", { name: "虛擬機" }).click();
  await expect(form).toContainText("刪除或重建虛擬機時，檔案會一起刪除");
  await form.getByRole("button", { name: "儲存 Agent 設定" }).click();
  await expect(page.locator("#toasts")).toContainText("已儲存");
  expect(sent[0]).toMatchObject({ files: "vm" });
  await expect(form).toContainText("檔案還在 Mac，下次重新啟動 uran 時搬移");
  await page.route("**/api/agents/detail**", async (route) => {
    const res = await route.fetch({ headers: { ...(await route.request().allHeaders()), "sec-fetch-site": "same-origin" } });
    const { files: _, ...rest } = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ json: rest });
  });
  await page.goto("/#/agents/reviewer");
  await expect(form.getByRole("heading", { name: "頭像" })).toBeVisible();
  await expect(seg).toHaveCount(0);
});

test("設定 → 自動清理：看得到上次與下次、立即清理；快取沒放在虛擬機時沒有那一列", async ({ page }) => {
  await login(page);
  await page.goto("/#/settings/cleanup");
  const row = (name: string) => page.locator("tbody tr").filter({ has: page.getByRole("button", { name: `立即清理${name}`, exact: true }) });
  await expect(row("套件快取")).toContainText("還不用清");
  await expect(row("建置快取")).toContainText("3.2 GiB");
  await expect(row("Agent 的暫存檔")).toContainText("等待中：沒有執行中的 Agent 容器");
  // 套件快取要確認
  await page.getByRole("button", { name: "立即清理套件快取" }).click();
  const sent = page.waitForRequest((r) => r.url().endsWith("/api/cleanup/run"));
  await page.getByRole("dialog", { name: "清除套件快取" }).getByRole("button", { name: "清除", exact: true }).click();
  expect((await sent).postDataJSON()).toEqual({ item: "package_cache" });
  await expect(page.locator("#toasts")).toContainText("已開始清理套件快取");
  await expect(row("套件快取")).toContainText("1.4 GiB");
  await page.getByRole("region", { name: "自動清理", exact: true }).getByRole("button", { name: "自動清理的說明" }).hover();
  await expect(page.locator(".tip-layer")).toContainText("填每幾天清一次，0 為不自動清");
  // 間隔：超過上限不能存，0 為不自動清
  const days = page.getByRole("textbox", { name: "建置快取 (天)", exact: true });
  await days.fill("366");
  await expect(page.getByText("0 到 365")).toBeVisible();
  await days.fill("0");
  await page.locator(".savebar").getByRole("button", { name: "儲存" }).click();
  await expect(page.locator(".savebar-n")).toHaveText("");
  await page.reload();
  await expect(row("建置快取")).toContainText("不自動清");
  await page.goto("/#/settings/agent");
  await page.getByRole("switch", { name: "套件快取放在虛擬機 (macOS)", exact: true }).click();
  await page.locator(".savebar").getByRole("button", { name: "儲存" }).click();
  await expect(page.locator(".savebar-n")).toHaveText("");
  await page.goto("/#/settings/cleanup");
  await expect(row("建置快取")).toBeVisible();
  await expect(row("套件快取")).toHaveCount(0);
});
