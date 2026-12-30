// 讀取中與讀取失敗不寫成「沒有」、錯誤在對的欄位、平板寬度放得下、markdown 的表格 (docs/web/components.md)

import { expect, test, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/delay?clear=1");
  await request.get("/__e2e/reset");
});

test("環境：port 與轉送讀取中為骨架，失敗時可重試，不寫「沒有」", async ({ page }) => {
  await login(page);
  await page.route("**/api/stream", (r) => r.abort());
  let mode: "slow" | "fail" | "ok" = "slow";
  await page.route(/\/api\/forwards(\/ports)?$/, async (r) => {
    if (mode === "slow") await new Promise((ok) => setTimeout(ok, 1500));
    return mode === "ok" ? r.fallback() : r.fulfill({ status: 504, json: { error: "uran core did not answer in time" } });
  });
  await page.goto("/#/environments");
  const card = page.getByRole("region", { name: "環境 default" });
  await expect(card.locator(".skel-row")).toHaveCount(2);
  await expect(card).not.toContainText("沒有 listen 的 port");
  mode = "fail";
  await expect(card.getByText("讀取失敗")).toHaveCount(2);
  await expect(card).not.toContainText("沒有轉送");
  await expect(page.locator("#toasts").getByRole("alert")).toContainText("重新整理確認後再試");
  mode = "ok";
  for (const n of [1, 0]) {
    await card.getByRole("button", { name: "重試" }).first().click();
    await expect(card.getByText("讀取失敗")).toHaveCount(n);
  }
});

test("轉送：主機 port 的錯誤在主機 port 欄，以中文顯示；總覽寫出容器與主機的 port", async ({ page }) => {
  await login(page);
  await page.goto("/#/environments");
  const open = async () => {
    await page.getByRole("button", { name: /^轉送 default 的 / }).first().click();
    await page.getByRole("menuitem", { name: /^暫時轉送/ }).click();
  };
  await open();
  const dlg = page.getByRole("dialog");
  await dlg.locator("[name=host_port]").fill("8080");
  await dlg.getByRole("button", { name: "確認轉送" }).click();
  await expect(dlg.locator(".field", { has: page.locator("[name=host_port]") }).getByRole("alert")).toHaveText("主機的 port 8080 已在轉送");
  await expect(dlg.locator(".field", { has: page.locator("[name=minutes]") }).getByRole("alert")).toHaveCount(0);
  await dlg.locator("[name=host_port]").fill("18080");
  await dlg.getByRole("button", { name: "確認轉送" }).click();
  await expect(dlg).toHaveCount(0);
  const f = (await page.request.get("/__e2e/lists").then(() => page.evaluate(async () => (await fetch("/api/forwards", { headers: { "X-Uran-CSRF": localStorage.getItem("uran.csrf")! } })).json()))) as { port: number; container_port: number }[];
  const mine = f.find((x) => x.port === 18080)!;
  await page.evaluate(() => localStorage.setItem("uran.dashboard", JSON.stringify({ items: [{ id: "forward", size: 1, hide: false }] })));
  await page.goto("/#/");
  await page.reload();
  await expect(page.locator("main")).toContainText(`:${mine.container_port} → 127.0.0.1:18080`);
});

test("工作模式：一個 Agent 讀取失敗時，其他 Agent 照常顯示與修改；失敗的不畫成沒勾選，可重試", async ({ page }) => {
  await login(page);
  let fail = true;
  await page.route(/\/api\/agents\/detail\?name=reviewer/, (r) => (fail ? r.fulfill({ status: 500, json: { error: "boom" } }) : r.fallback()));
  await page.goto("/#/settings/modes");
  await expect(page.getByRole("checkbox", { name: "main 的指揮" })).toBeChecked();
  await expect(page.getByRole("checkbox", { name: "auto-1 的任務佇列" })).toBeChecked();
  await expect(page.getByRole("checkbox", { name: "reviewer 的指揮" })).toHaveCount(0);
  fail = false;
  await page.getByRole("button", { name: "重試讀取 reviewer 的工作模式" }).click();
  await expect(page.getByRole("checkbox", { name: "reviewer 的指揮" })).toBeVisible();
});

test("總覽：環境 widget 已有資料時，背景更新失敗仍保留內容", async ({ page }) => {
  await login(page);
  await page.evaluate(() => localStorage.setItem("uran.dashboard", JSON.stringify({ items: [{ id: "envs", size: 2, hide: false }] })));
  // 串流：把環境的推送換成失敗
  await page.route("**/api/stream", (r) => r.fulfill({ status: 200, contentType: "text/event-stream", body: `event: data\ndata: ${JSON.stringify({ topic: "/api/environments", status: 504, age: 0, body: { error: "uran core did not answer in time" } })}\n\n` }));
  await page.reload();
  const row = page.locator("main").getByRole("button", { name: "web", exact: true }).first();
  await expect(row).toBeVisible();
  await expect(page.locator("main").getByText("更新失敗，顯示的是先前的資料").first()).toBeVisible({ timeout: 10_000 });
  await expect(row).toBeVisible();
});

test("平板與筆電寬度：設定、私有 registry 與系統的內容不超出卡片，操作看得到", async ({ page }) => {
  await login(page);
  const over = () => page.locator("#main").evaluate((m) => [...m.querySelectorAll(".tablewrap, .form, .side-main")].filter((e) => e.scrollWidth > e.clientWidth + 1).map((e) => e.className));
  for (const width of [1280, 1100, 900, 768, 721]) {
    await page.setViewportSize({ width, height: 800 });
    for (const h of ["#/settings/webui", "#/settings/claude", "#/settings/modes", "#/settings/registries", "#/system"]) {
      await page.goto(`/${h}`);
      await expect(page.locator("#main :is(table, .cl-items)").first()).toBeVisible();
      await expect(page.locator("#main :is(.skel, .waiting)")).toHaveCount(0);
      expect(await over(), `${h} ${width}`).toEqual([]);
    }
    await page.goto("/#/settings/registries");
    await expect(page.getByRole("button", { name: "移除 npm 的 nexus" })).toBeInViewport({ ratio: 1 });
  }
  // 系統：放不下的欄位在服務名稱下方，多個 port 只寫第一個
  await page.goto("/#/system");
  await expect(page.getByRole("row", { name: /titania/ }).locator(".sys-more")).toContainText("127.0.0.1:1781->1781/tcp");
  await expect(page.getByRole("img", { name: /^全部的 port：.*\[::1\]/ })).toBeVisible();
});

test("提問卡片：兩張卡片的選擇互不影響；輸入法選字的 Enter 不送出", async ({ page }) => {
  await login(page);
  await page.goto("/#/chats/new?agent=main");
  await page.getByRole("textbox", { name: "第一句" }).fill("問我複選");
  await page.getByRole("button", { name: "送出" }).click();
  const main = page.getByRole("region", { name: "對話", exact: true }).last();
  const cards = main.getByRole("group", { name: "Agent 的問題" });
  const next = page.getByRole("textbox", { name: "下一句" });
  await cards.first().getByRole("button", { name: "JSON" }).click();
  await cards.first().getByRole("button", { name: "日期" }).click();
  await cards.first().getByRole("button", { name: "送出回答" }).click();
  await expect(main.locator(".ch-text").last()).toContainText("已處理");
  await next.fill("問我複選");
  await page.getByRole("button", { name: "送出" }).click();
  await expect(cards).toHaveCount(2);
  // 新的卡片從頭開始；舊的已收合
  await expect(cards.last()).toContainText("1/2");
  await expect(cards.last().locator('[aria-pressed="true"]')).toHaveCount(0);
  await expect(cards.first().locator("summary")).toContainText("2 個問題");

  await page.goto("/#/chats/new?agent=main");
  await page.getByRole("textbox", { name: "第一句" }).fill("問我格式");
  await page.getByRole("button", { name: "送出" }).click();
  const q = page.getByRole("region", { name: "對話", exact: true }).last().getByRole("group", { name: "Agent 的問題" });
  await q.getByRole("button", { name: "其他" }).click();
  const other = q.getByPlaceholder("輸入其他回答");
  await other.fill("ㄗˋ");
  // Safari：compositionend 之後才送 keydown (isComposing 為 false，keyCode 為 229)
  await other.evaluate((el) => el.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", keyCode: 229, bubbles: true, cancelable: true } as KeyboardEventInit)));
  await page.waitForTimeout(300);
  await expect(other).toBeVisible();
  await other.press("Enter");
  await expect(page.locator(".ch-bubble").last()).toHaveText("要用哪種格式？：ㄗˋ");
});

test("提問卡片：回答到一半 Agent 又問了一題，選好的與打到一半的都還在", async ({ page }) => {
  await login(page);
  await page.goto("/#/chats/new?agent=main");
  await page.getByRole("textbox", { name: "第一句" }).fill("問我複選還有");
  await page.getByRole("button", { name: "送出" }).click();
  const q = page.getByRole("region", { name: "對話", exact: true }).last().getByRole("group", { name: "Agent 的問題" });
  await q.getByRole("button", { name: "JSON" }).click();
  await q.getByRole("button", { name: "其他" }).click();
  await q.getByPlaceholder("輸入其他回答").fill("備");
  await expect(q).toContainText("2/3");
  await expect(q.getByPlaceholder("輸入其他回答")).toHaveValue("備");
  await q.getByRole("button", { name: "下一題", exact: true }).click();
  await q.getByRole("button", { name: "不要" }).click();
  await q.getByRole("button", { name: "送出回答" }).click();
  await expect(page.locator(".ch-bubble").last()).toContainText("JSON");
  await expect(page.locator(".ch-bubble").last()).toContainText("備");
});

test("分頁隱藏：待核准增加時標題跟著變，點通知到核准頁；發不出通知時說明", async ({ page }) => {
  await page.addInitScript(() => {
    const made: unknown[] = [];
    class N {
      static permission = "granted";
      static requestPermission = async () => "granted";
      onclick: (() => void) | null = null;
      constructor(_t: string, public o: { body: string }) {
        if ((window as unknown as { __deny?: boolean }).__deny) throw new TypeError("Illegal constructor");
        made.push(this);
      }
      close() {}
    }
    Object.assign(window, { __made: made });
    Object.defineProperty(window, "Notification", { value: N });
  });
  await page.clock.install();
  await login(page);
  await page.goto("/#/settings/general");
  const card = page.getByRole("region", { name: "這個瀏覽器" });
  const sw = card.getByRole("switch", { name: "核准通知" });
  await page.evaluate(() => Object.assign(window, { __deny: true }));
  await sw.click();
  await expect(card.getByRole("alert")).toContainText("不能由網頁發通知");
  await expect(sw).not.toBeChecked();
  await page.evaluate(() => Object.assign(window, { __deny: false }));
  await sw.click();
  await expect(sw).toBeChecked();
  await expect(page).toHaveTitle(/^\(1\)/);
  await page.evaluate(() => {
    Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await page.request.get("/__e2e/approvals?add=1");
  await page.clock.runFor(61_000);
  await expect(page).not.toHaveTitle(/^\(1\)/);
  await expect.poll(() => page.evaluate(() => (window as unknown as { __made: { o: { body: string } }[] }).__made.at(-1)!.o.body)).toMatch(/筆待核准$/);
  await page.evaluate(() => (window as unknown as { __made: { onclick: () => void }[] }).__made.at(-1)!.onclick());
  await expect(page).toHaveURL(/#\/approvals$/);
  await page.request.get("/__e2e/approvals?reset=1");
});
