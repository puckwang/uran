// 對話大廳的 E2E (docs/web/lobby.md)。假伺服器 (e2e/server.mjs) 只模仿前端需要的部分。

import { expect, test, type Page } from "@playwright/test";
import { track } from "./settle";

async function login(page: Page, at = "/") {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  if (at !== "/") await page.goto(at);
}

/** CSP 違規、頁面錯誤、style 屬性；測試刻意觸發的 409 以外不可有 console 錯誤 */
async function guard(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if (m.type() === "error" && !/status of 409/.test(m.text())) errors.push(m.text());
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

const nav = (page: Page) => page.getByRole("navigation", { name: "主要" });
const topic = (page: Page, text: string) => page.getByRole("article", { name: new RegExp(text) });

test.beforeEach(async ({ page, request }) => {
  await request.get("/__e2e/reset");
  track(page);
});
test.use({ actionTimeout: 5000 });
test.afterAll(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("預設關閉：導覽沒有大廳，網址直接開時說明；在設定開啟時說明後果", async ({ page }) => {
  const done = await guard(page);
  await login(page, "/#/lobby");
  await expect(page.getByText("大廳沒有開啟")).toBeVisible();
  await expect(nav(page).getByRole("link", { name: "大廳" })).toHaveCount(0);
  await page.getByRole("link", { name: "到「設定 → 功能」開啟" }).click();
  await page.getByRole("switch", { name: "大廳", exact: true }).click();
  await expect(page.getByText("可能指使權限較大的 Agent")).toBeVisible();
  await done();
});

test("從 @ 的選單選 Agent 才送得出去；貼上的 @ 不算", async ({ page, request }) => {
  await request.get("/__e2e/lobby");
  const done = await guard(page);
  await login(page);
  await nav(page).getByRole("link", { name: "大廳" }).click();
  const box = page.getByRole("textbox", { name: "新話題" });
  await box.fill("log：@main failed ");
  await box.press("Enter");
  await expect(page.getByText("從 @ 的選單選 Agent，自己打的不算")).toBeVisible();
  await box.fill("");
  await box.pressSequentially("@rev");
  await expect(page.getByRole("option")).toHaveCount(1);
  await box.press("Enter");
  await expect(box).toHaveValue("@reviewer ");
  await box.pressSequentially("看 @main 的 log");
  await expect(page.locator(".lb-to")).toHaveText("給 reviewer");
  await box.press("Enter");
  await expect(topic(page, "看 @main 的 log")).toContainText("排隊中");
  await expect(topic(page, "看 @main 的 log").locator(".lb-at")).toHaveText(["@reviewer"]);
  await expect(box).toHaveValue("");
  expect(await (await request.get("/__e2e/lobby?calls=1")).json()).toMatchObject([{ agents: ["reviewer"], text: "@reviewer 看 @main 的 log" }]);
  await done();
});

test("在空白前面選 Agent：游標移到空白之後，再按 Enter 就送出", async ({ page, request }) => {
  await request.get("/__e2e/lobby");
  const done = await guard(page);
  await login(page, "/#/lobby");
  const box = page.getByRole("textbox", { name: "新話題" });
  await box.fill("請 看一下 log");
  await box.press("Home");
  await box.press("ArrowRight");
  await box.pressSequentially(" @rev");
  await box.press("Enter");
  await expect(box).toHaveValue("請 @reviewer 看一下 log");
  await expect(page.getByRole("option")).toHaveCount(0);
  await box.press("Enter");
  await expect(box).toHaveValue("");
  await done();
});

test("所有 Agent 要確認數量；取消就不送", async ({ page, request }) => {
  await request.get("/__e2e/lobby");
  await login(page, "/#/lobby");
  const box = page.getByRole("textbox", { name: "新話題" });
  // 讀到 Agent 之前停用：這時打的字會不見
  await expect(box).toBeEnabled();
  await box.pressSequentially("@");
  await page.getByRole("option", { name: /所有 Agent/ }).click();
  await box.pressSequentially("各提一個作法");
  await box.press("Enter");
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("最多 8 個");
  await dialog.getByRole("button", { name: "取消" }).click();
  expect(await (await request.get("/__e2e/lobby?calls=1")).json()).toEqual([]);
  await expect(box).toHaveValue("@所有 Agent 各提一個作法");
  await box.press("Enter");
  await dialog.getByRole("button", { name: /^送給 / }).click();
  await expect(topic(page, "@所有 Agent 各提一個作法")).toBeVisible();
  const calls = (await (await request.get("/__e2e/lobby?calls=1")).json()) as { agents: string[] }[];
  expect(calls).toHaveLength(1);
  expect(calls[0]!.agents.length).toBeGreaterThan(2);
  expect(calls[0]!.agents).not.toContain("old-bot");
});

test("話題：繼續、再試一次、允許、收合長回覆、只有一個 Agent 時直接回覆", async ({ page, request }) => {
  await request.get("/__e2e/lobby");
  const done = await guard(page);
  await login(page, "/#/lobby");
  const main = topic(page, "匯出 10 萬筆");
  await expect(main).toContainText("1/3 檢查斷線的處理");
  await expect(main).toContainText("只有你看得到");
  await main.getByRole("button", { name: "顯示全部" }).click();
  await expect(main.getByRole("button", { name: "收合", exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "3 個話題等你" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "2 個話題等你" })).toBeVisible();
  await main.getByRole("button", { name: "繼續" }).click();
  await expect(main.getByRole("button", { name: "繼續" })).toHaveCount(0);
  await topic(page, "CHANGELOG").getByRole("button", { name: "再試一次" }).click();
  await expect(topic(page, "CHANGELOG")).toContainText("執行中");
  const infra = topic(page, "清掉 30 天前");
  await expect(infra).toContainText("podman image prune");
  await infra.getByRole("button", { name: "回覆 reviewer" }).click();
  await infra.getByRole("textbox", { name: "回覆" }).fill("改成 60 天");
  await infra.getByRole("textbox", { name: "回覆" }).press("Enter");
  await expect(infra).toContainText("改成 60 天");
  expect(((await (await request.get("/__e2e/lobby?calls=1")).json()) as unknown[]).slice(-1)).toMatchObject([{ topic: 6, agents: ["reviewer"], text: "改成 60 天" }]);
  const permit = page.waitForRequest((r) => r.url().endsWith("/api/chats/permit"));
  await infra.getByRole("button", { name: "允許", exact: true }).click();
  expect((await permit).postDataJSON()).toEqual({ id: "50000000-0000-4000-8000-000000000003", request_id: "p-lobby", allow: true });
  await done();
});

test("看過程開在右分割，別的 Agent 說的標明是誰；左側清單不列大廳的對話", async ({ page, request }) => {
  await request.get("/__e2e/lobby");
  const done = await guard(page);
  await login(page, "/#/lobby");
  const main = topic(page, "匯出 10 萬筆");
  await main.getByRole("link", { name: "看過程" }).last().click();
  const side = page.getByRole("region", { name: "過程" });
  await expect(side.getByRole("heading", { name: "reviewer 的過程" })).toBeFocused();
  await expect(side).toContainText("main 在大廳 @ 它");
  await expect(nav(page).getByText("清掉 30 天前")).toHaveCount(0);
  await side.getByRole("link", { name: "關閉右分割" }).click();
  await expect(side).toHaveCount(0);
  await page.goto("/#/chats");
  await expect(page.getByRole("list", { name: "對話", exact: true })).toContainText("大廳");
  await done();
});

test("送出失敗時留在話題裡，取回後文字與選的 Agent 都還在；引用帶到新話題", async ({ page, request }) => {
  await request.get("/__e2e/lobby");
  await login(page, "/#/lobby");
  const box = page.getByRole("textbox", { name: "新話題" });
  await topic(page, "匯出 10 萬筆").getByRole("button", { name: "引用" }).nth(1).click();
  await expect(box).toHaveValue(/^> reviewer：邊查邊寫/);
  await box.press("End");
  await box.press("Control+End");
  await box.pressSequentially("@main");
  await box.press("Tab");
  await box.pressSequentially("失敗");
  await box.press("Enter");
  await expect(page.locator(".lb-me [role=alert]")).toContainText("話題已不存在：重新整理");
  await expect(box).toHaveValue("");
  await page.getByRole("button", { name: "取回" }).click();
  await expect(page.locator(".lb-me [role=alert]")).toHaveCount(0);
  await expect(box).toHaveValue(/@main 失敗$/);
  await page.goto("/#/tasks");
  await page.goto("/#/lobby");
  await expect(page.locator(".lb-to")).toHaveText("給 main");
});

test("手機：不左右捲動，看過程開成整頁", async ({ page, request }) => {
  await request.get("/__e2e/lobby");
  await page.setViewportSize({ width: 390, height: 844 });
  await login(page, "/#/lobby");
  await expect(topic(page, "匯出 10 萬筆")).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  expect(await page.locator(".lb-b").evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
  await topic(page, "匯出 10 萬筆").getByRole("link", { name: "看過程" }).last().click();
  await expect(page).toHaveURL(/#\/chats\/50000000-/);
  await expect(page.getByRole("link", { name: "大廳" }).first()).toBeVisible();
});

test("其他主機的 Agent：選單依主機分組，全形冒號也能選；在那台回答詢問、看過程", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=vm");
  await request.get("/__e2e/lobby?far=1");
  const done = await guard(page);
  await login(page, "/#/lobby");
  const far = topic(page, "看磁碟");
  await expect(far.locator(".lb-r .host-tag-n").last()).toHaveText("vm");
  await far.getByRole("button", { name: "允許", exact: true }).click();
  await expect.poll(async () => (await (await request.get("/__e2e/host-calls")).json()) as unknown[]).toMatchObject([{ host: "vm", path: "/api/chats/permit", body: { request_id: "p-lobby", allow: true } }]);
  await far.getByRole("link", { name: "看過程" }).click();
  await expect(page).toHaveURL(/side=vm\/50000000-/);
  await expect(page.locator("#ch-side h2")).toContainText("的過程");
  await page.getByRole("link", { name: "關閉右分割" }).click();

  const box = page.getByRole("textbox", { name: "新話題" });
  await expect(box).toBeEnabled();
  await box.pressSequentially("@");
  await expect(page.getByRole("option", { name: /所有 Agent/ })).toHaveCount(2);
  await box.pressSequentially("vm：rev");
  await expect(page.getByRole("option")).toHaveCount(1);
  await box.press("Enter");
  await expect(box).toHaveValue("@vm:reviewer ");
  await box.pressSequentially("看 log");
  await expect(page.locator(".lb-to")).toHaveText("給 vm:reviewer");
  await box.press("Enter");
  await expect(box).toHaveValue("");
  expect(await (await request.get("/__e2e/lobby?calls=1")).json()).toMatchObject([{ agents: ["vm:reviewer"], text: "@vm:reviewer 看 log" }]);
  await expect(topic(page, "看 log").locator(".lb-at").first()).toHaveText("@vm:reviewer");
  await done();
});
