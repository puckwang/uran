// 第二輪改版 (docs/web/screens.md)：GitLab 的卡片與批次分派、Agent 的頭像圖示與同時執行數、導覽對話的篩選選單。
import { expect, test, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

/** CSP 違規、頁面錯誤、alert；刻意觸發的 400、409 以外不可有 console 錯誤 */
async function guard(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if ((m.type() === "error" || m.type() === "warning") && !/status of 40[09]/.test(m.text())) errors.push(m.text());
  });
  page.on("dialog", async (d) => {
    errors.push(`dialog: ${d.message()}`);
    await d.dismiss();
  });
  return async () => {
    expect(errors).toEqual([]);
    expect(await page.locator("main [style], aside [style], dialog [style]").count()).toBe(0);
  };
}

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("GitLab：卡片檢視 (記住選擇)、批次選取 (有任務的不能選)、分派給 Agent (不受信任的不自動開始)", async ({ page, request }) => {
  await request.get("/__e2e/queue?agents=main");
  const done = await guard(page);
  await login(page);
  await page.goto("/#/gitlab");
  const main = page.locator("main");
  // 列表：有任務的 MR 不能選
  await expect(main.getByRole("checkbox", { name: "選取 group/app!34" })).toBeDisabled();
  await main.getByRole("checkbox", { name: "選取 group/app!35" }).check();
  await expect(main.getByRole("button", { name: "分派給 Agent (1)" })).toBeVisible();
  // 卡片：選取跨檢視保留；有任務的卡片顯示 Agent 頭像
  await main.getByRole("button", { name: "卡片" }).click();
  const cards = main.locator(".gl-card");
  await expect(cards).toHaveCount(4);
  await expect(cards.filter({ hasText: "group/app!35" }).getByRole("checkbox")).toBeChecked();
  await expect(cards.filter({ hasText: "group/app!34" }).locator(".gl-card-f")).toContainText("#12");
  await expect(cards.filter({ hasText: "group/app!34" }).locator(".gl-card-f .av")).toHaveCount(1);
  await cards.filter({ hasText: "group/app!36" }).getByRole("checkbox").check();
  await page.reload();
  await expect(main.locator(".gl-card")).toHaveCount(4);
  // 重新整理後選取清空
  await expect(main.getByRole("button", { name: /^分派給 Agent/ })).toHaveCount(0);
  await main.locator(".gl-card").filter({ hasText: "group/app!35" }).getByRole("checkbox").check();
  await main.locator(".gl-card").filter({ hasText: "group/app!36" }).getByRole("checkbox").check();
  await main.getByRole("button", { name: "分派給 Agent (2)" }).click();
  const dlg = page.getByRole("dialog", { name: "分派 2 個項目給 Agent" });
  await expect(dlg.locator(".gl-dispatch li")).toHaveCount(2);
  await expect(dlg.locator(".gl-dispatch .tag.warn")).toHaveText("不受信任");
  await expect(dlg.locator(".tip")).toHaveAttribute("aria-label", "1 個不受信任的項目不會自動開始");
  await dlg.getByRole("textbox").fill("請先跑測試");
  await dlg.getByRole("button", { name: "分派" }).click();
  await expect(dlg).toHaveCount(0);
  await expect(page.getByRole("status").filter({ hasText: /^已分派給 main/ })).toBeVisible();
  expect(await (await page.request.get("/__e2e/dispatched")).json()).toEqual([
    { kind: "mr", project: "7", iid: 35, agent: "main", start: true },
    { kind: "mr", project: "7", iid: 36, agent: "main", start: true },
  ]);
  // 分派後選取清空
  await expect(main.getByRole("button", { name: /^分派給 Agent/ })).toHaveCount(0);
  // 回到列表
  await main.getByRole("button", { name: "列表" }).click();
  await expect(main.locator(".gl-card")).toHaveCount(0);
  await done();
});

test("Agent：頭像的圖示、同時執行的任務", async ({ page }) => {
  const done = await guard(page);
  await login(page);
  await page.goto("/#/agents/main");
  const form = page.locator("main").getByRole("form", { name: "Agent 設定" });
  const icons = page.getByRole("radiogroup", { name: "頭像的圖示" });
  const colors = page.getByRole("radiogroup", { name: "頭像的顏色" });
  const style = page.getByRole("group", { name: "頭像的樣式" });
  const preview = page.locator(".av-lg");
  await expect(icons.getByRole("radio")).toHaveCount(57);
  await expect(colors.getByRole("radio")).toHaveCount(17);
  await expect(icons.getByRole("radio", { name: "名稱的第一個字" })).toBeChecked();
  await expect(colors.getByRole("radio", { name: "自動 (依名稱)" })).toBeChecked();
  await expect(preview).toHaveText("M");
  await icons.getByRole("radio", { name: "火箭" }).click();
  await colors.getByRole("radio", { name: "天藍" }).click();
  await expect(preview).toHaveCSS("background-color", "rgb(3, 105, 161)");
  // 只有圖示：底色拿掉，顏色到圖示上
  await style.getByRole("button", { name: "只有圖示" }).click();
  await expect(preview).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
  await expect(preview).toHaveCSS("color", "rgb(3, 105, 161)");
  // 方向鍵換下一個顏色
  await colors.getByRole("radio", { name: "天藍" }).press("ArrowRight");
  await expect(colors.getByRole("radio", { name: "青", exact: true })).toBeChecked();
  // 同時執行在模式的任務佇列卡片 (任務佇列開著才能改)
  await page.getByRole("navigation", { name: "Agent 的區塊" }).getByRole("link", { name: "模式" }).click();
  await form.getByRole("switch", { name: "任務佇列" }).click();
  await form.getByRole("combobox", { name: "同時執行的任務" }).click();
  await page.getByRole("option", { name: "3 個", exact: true }).click();
  const save = page.waitForRequest((r) => r.url().endsWith("/api/agents/save"));
  await form.getByRole("button", { name: "儲存 Agent 設定" }).click();
  await page.getByRole("dialog", { name: "放寬工作模式" }).getByRole("button", { name: "儲存" }).click();
  const body = (await save).postDataJSON();
  expect([body.icon, body.color, body.icon_only, body.parallel, body.modes]).toEqual(["rocket", "cyan", true, 3, ["coordinate", "tasks"]]);
  await expect(page.locator("#toasts").getByRole("status").filter({ hasText: "已儲存 Agent 設定" })).toBeVisible();
  await page.goto("/#/agents/main");
  await page.reload();
  await expect(icons.getByRole("radio", { name: "火箭" })).toBeChecked();
  await expect(colors.getByRole("radio", { name: "青", exact: true })).toBeChecked();
  await expect(style.getByRole("button", { name: "只有圖示" })).toHaveAttribute("aria-pressed", "true");
  // 其他頁的頭像跟著換
  await page.goto("/#/agents");
  await expect(page.locator(".acard").filter({ has: page.getByRole("heading", { name: "main", exact: true }) }).locator(".av")).toHaveClass(/av-10 .*av-plain/);
  await done();
});

test("導覽的對話：篩選收在圖示按鈕的選單 (Agent)，套用時按鈕標示", async ({ page, request }) => {
  const done = await guard(page);
  await request.get("/__e2e/coordinator");
  await login(page);
  const nav = page.getByRole("navigation", { name: "主要" });
  const rows = nav.locator(".navc-rows").first().locator(".navc-row");
  const filter = nav.getByRole("button", { name: "篩選對話" });
  await expect(filter).not.toHaveClass(/\bon\b/);
  // Thread 的計畫進度：頭像外框為進度環 (完成 2/4)，文字在 aria-label
  const planned = nav.locator(".navc-row", { hasText: "修登入 30 分鐘就逾時" });
  await expect(planned).toHaveAttribute("aria-label", /計畫 2\/4$/);
  await expect(planned.locator(".av-prog-fg")).toHaveAttribute("stroke-dasharray", "50 100");
  await filter.click();
  await page.getByRole("menuitemradio", { name: "reviewer" }).click();
  await expect(filter).toHaveClass(/\bon\b/);
  await expect(rows.filter({ hasNotText: "" })).not.toHaveCount(0);
  for (const label of await rows.evaluateAll((es) => es.map((e) => e.getAttribute("aria-label") ?? ""))) expect(label).toContain("reviewer");
  await filter.click();
  await page.getByRole("menuitemradio", { name: "所有 Agent" }).click();
  await expect(filter).not.toHaveClass(/\bon\b/);
  await done();
});

test("怎麼建立：展開後留著，列出步驟、連結與要勾的權限", async ({ page }) => {
  const check = await guard(page);
  await login(page);
  await page.goto("/#/settings/secrets");
  await page.getByRole("button", { name: "怎麼建立" }).click();
  const steps = page.locator(".steps");
  const link = steps.getByRole("link", { name: "Personal access tokens" });
  await expect(link).toHaveAttribute("href", "https://gitlab.example.com/-/user_settings/personal_access_tokens?name=uran-bot&description=uran+GitLab+connector+%28oberon%29");
  await expect(link).toHaveAttribute("rel", "noopener noreferrer");
  await expect(steps.getByRole("table")).toHaveCount(3);
  await expect(steps.getByRole("table", { name: "Group and project" }).getByRole("row", { name: /^Markdown Upload/ })).toContainText("Read");
  // 滑鼠移開、點其他欄位都不會消失
  await page.getByLabel("anthropic-api-key").click();
  await expect(steps).toBeVisible();
  await page.getByRole("button", { name: "收合", exact: true }).click();
  await expect(steps).toHaveCount(0);

  // GitLab 設定：依輸入中的網址；不是 https 時不給
  await page.goto("/#/settings/gitlab");
  await page.getByRole("button", { name: "怎麼建立" }).click();
  await expect(link).toHaveAttribute("href", /^https:\/\/gitlab\.example\.com\/-\/user_settings\/personal_access_tokens\?/);
  await expect(steps.getByRole("link", { name: "Secret" })).toHaveAttribute("href", "#/settings/secrets");
  await page.getByLabel("網址", { exact: true }).fill("http://gitlab.example.com");
  await expect(steps).toHaveCount(0);
  await expect(page.locator("main")).toContainText("設定 GitLab 網址後可建立 token");
  await check();
});

test("私有 registry：npm 的 Bearer 才有「Nexus 怎麼取得」", async ({ page }) => {
  const check = await guard(page);
  await login(page);
  await page.goto("/#/settings/registries");
  await page.locator("main").getByRole("button", { name: "新增", exact: true }).click();
  const dialog = page.getByRole("dialog");
  const how = dialog.getByRole("button", { name: "Nexus 怎麼取得" });
  await expect(how).toHaveCount(0);
  await dialog.getByRole("combobox", { name: "認證" }).click();
  await page.getByRole("option", { name: "Bearer" }).click();
  await how.click();
  await expect(dialog.locator(".steps")).toContainText("npm login --registry=<網址> --auth-type=legacy");
  await check();
});
