// 對話輸入框 (docs/web/chats.md)：立即送出、附加檔案、`/` 選單

import { expect, test, type Page } from "@playwright/test";
// @ts-expect-error 沒有 @types/node
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
// @ts-expect-error 沒有 @types/node
import { tmpdir } from "node:os";
import { track } from "./settle";

// 沒有 @types/node
declare const Buffer: { from(s: string, encoding?: string): never; alloc(size: number, fill?: number): never };

const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==", "base64");

async function login(page: Page) {
  track(page);
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

/** 開始一段對話，停在權限詢問 (回合進行中) */
async function waiting(page: Page) {
  await login(page);
  await page.goto("/#/chats/new");
  await page.getByRole("textbox", { name: "第一句" }).fill("加上匯出");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("region", { name: "權限詢問" })).toBeVisible();
  return page.getByRole("textbox", { name: "下一句" });
}

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("Enter 排入、可以改成立即送出；Ctrl+Enter 直接中斷", async ({ page }) => {
  const box = await waiting(page);
  const bodies: unknown[] = [];
  page.on("request", (r) => r.method() === "POST" && r.url().includes("/api/chats/send") && bodies.push(r.postDataJSON()));
  await box.fill("先不要改測試");
  await box.press("Enter");
  const queue = page.getByRole("list", { name: "排入的訊息" });
  await expect(queue.getByRole("listitem")).toContainText("先不要改測試");
  await queue.getByRole("button", { name: "立即送出" }).click();
  await expect(queue).toHaveCount(0);
  await expect(page.locator(".ch-bubble").last()).toContainText("先不要改測試");
  await expect(page.getByText("收到，改做這個。")).toBeVisible();
  // 中斷的詢問不能再回答，也不說是你拒絕的
  await expect(page.getByRole("button", { name: "允許", exact: true })).toHaveCount(0);
  await expect(page.locator(".ch-permit-r")).not.toContainText("已拒絕");
  await box.fill("再改");
  await box.press("Control+Enter");
  await expect(box).toHaveValue("");
  expect(bodies[0]).not.toHaveProperty("now");
  expect(bodies[2]).toMatchObject({ text: "再改", now: true });
});

test("附加檔案：選擇、貼上、拖放、移除；送出後看得到，圖片可以打開", async ({ page }) => {
  await login(page);
  await page.goto("/#/chats/new");
  const form = page.locator("form.cmp");
  const box = page.getByRole("textbox", { name: "第一句" });
  await form.locator("input[type=file]").setInputFiles([
    { name: "畫面.png", mimeType: "image/png", buffer: PNG },
    { name: "log.txt", mimeType: "text/plain", buffer: Buffer.alloc(1_300_000, 97) },
  ]);
  const list = page.getByRole("list", { name: "要附加的檔案" });
  await expect(list.getByRole("listitem")).toHaveCount(2);
  await expect(list.locator("img")).toHaveCount(1);
  for (const [type, on] of [["drop", "form.cmp"], ["paste", "form.cmp textarea"]] as const) {
    await page.evaluate(
      ([t, sel]) => {
        const d = new DataTransfer();
        d.items.add(new File(["x"], `${t}.txt`, { type: "text/plain" }));
        const init = { bubbles: true, cancelable: true };
        document.querySelector(sel!)!.dispatchEvent(t === "drop" ? new DragEvent("drop", { ...init, dataTransfer: d }) : new ClipboardEvent("paste", { ...init, clipboardData: d }));
      },
      [type, on],
    );
    await expect(list).toContainText(`${type}.txt`);
    await list.getByRole("button", { name: `移除 ${type}.txt` }).click();
  }
  await expect(list.getByRole("listitem")).toHaveCount(2);
  // 換頁再回來還在；沒有文字也可以送
  await page.goto("/#/chats");
  await page.goto("/#/chats/new");
  await expect(list.getByRole("listitem")).toHaveCount(2);
  await page.getByRole("button", { name: "送出" }).click();
  await expect(box).toHaveCount(0);
  const sent = page.locator(".ch-bubble").first();
  await expect(sent.getByRole("list", { name: "附加的檔案" }).getByRole("listitem")).toHaveCount(2);
  await expect(sent).toContainText("log.txt");
  await expect(sent).not.toContainText("/uploads/");
  await sent.getByRole("button", { name: "放大畫面.png" }).click();
  await expect(page.getByRole("dialog").locator("img")).toBeVisible();
  await page.keyboard.press("Escape");
  // 重新載入後從 uran 讀回
  await page.reload();
  await sent.getByRole("button", { name: "顯示畫面.png" }).click();
  await expect(sent.locator("img")).toBeVisible();
});

test("加入後檔案被修改、刪除仍能送出；拖進來的資料夾說明原因", async ({ page }) => {
  await login(page);
  await page.goto("/#/chats/new");
  const input = page.locator("form.cmp input[type=file]");
  const list = page.getByRole("list", { name: "要附加的檔案" }).getByRole("listitem");
  // 不用 outputPath：含測試名稱的中文，沒設 locale 的 Chromium 開不了
  const tmp: string = mkdtempSync(`${tmpdir()}/uran-e2e-`);
  const path = `${tmp}/shot.png`;
  writeFileSync(path, "before");
  await input.setInputFiles(path);
  // 有預覽就是讀完了
  await expect(list.locator("img")).toHaveCount(1);
  writeFileSync(path, "changed later");
  rmSync(path);

  const dir = `${tmp}/folder`;
  mkdirSync(dir);
  const box = (await page.locator("form.cmp").boundingBox())!;
  const cdp = await page.context().newCDPSession(page);
  for (const type of ["dragEnter", "dragOver", "drop"] as const) await cdp.send("Input.dispatchDragEvent", { type, x: box.x + 40, y: box.y + 15, data: { items: [], files: [dir], dragOperationsMask: 1 } });
  await expect(page.getByRole("alert")).toContainText("讀不到 folder");
  await expect(list).toHaveCount(1);

  const sent = page.waitForRequest((r) => r.url().endsWith("/api/chats/upload"));
  await page.getByRole("button", { name: "送出" }).click();
  expect((await sent).postDataJSON()).toMatchObject({ bytes: 6, data: "YmVmb3Jl" });
  await expect(page.locator(".ch-bubble").first()).toContainText("shot.png");
  rmSync(tmp, { recursive: true });
});

test("不收的檔案說明原因，訊息與檔案留著", async ({ page }) => {
  await login(page);
  await page.goto("/#/chats/new");
  const box = page.getByRole("textbox", { name: "第一句" });
  const input = page.locator("form.cmp input[type=file]");
  await input.setInputFiles([{ name: "空.txt", mimeType: "text/plain", buffer: Buffer.alloc(0) }]);
  await expect(page.getByRole("alert")).toContainText("空.txt 是空的");
  await input.setInputFiles([{ name: "id.pem", mimeType: "text/plain", buffer: Buffer.from("x") }]);
  await box.fill("看這個");
  await box.press("Enter");
  await expect(page.locator(".ch-out [role=alert]")).toContainText("不收 id.pem");
  await page.getByRole("button", { name: "取回" }).click();
  await expect(box).toHaveValue("看這個");
  await page.getByRole("button", { name: "移除 id.pem" }).click();
  await expect(page.getByRole("list", { name: "要附加的檔案" })).toHaveCount(0);
});

test("/ 選單：列出 Skill，鍵盤選取，打完名稱按 Enter 直接送出", async ({ page }) => {
  await login(page);
  await page.goto("/#/chats/new");
  const box = page.getByRole("textbox", { name: "第一句" });
  const menu = page.getByRole("listbox", { name: "流程與 Skill" });
  await box.fill("/");
  await expect(menu.getByRole("option")).toHaveCount(4);
  await expect(menu).toContainText("檢查目前的變更有沒有錯");
  await box.press("ArrowDown");
  await box.press("Enter");
  await expect(box).toHaveValue("/concise:concise ");
  await expect(menu).toHaveCount(0);
  await box.fill("/review");
  await expect(menu.getByRole("option")).toHaveText([/code-review/]);
  await box.fill("/simplify");
  await expect(menu).toBeVisible();
  await box.press("Enter");
  await expect(page.locator(".ch-bubble").first()).toContainText("/simplify");
});

test("句子中間也能選 Skill：標出會用到的，送出後在對話裡是標籤；路徑與「和/或」不列", async ({ page }) => {
  await login(page);
  await page.goto("/#/chats/new");
  const box = page.getByRole("textbox", { name: "第一句" });
  const menu = page.getByRole("listbox", { name: "流程與 Skill" });
  const marks = page.locator(".cmp-marks mark");
  await box.pressSequentially("和/或、src/co");
  await expect(menu).toHaveCount(0);
  await box.fill("");
  await box.pressSequentially("改好這段後用/con");
  await expect(menu.getByRole("option")).toHaveText([/concise:concise/]);
  await box.press("Enter");
  await expect(box).toHaveValue("改好這段後用/concise:concise ");
  await expect(marks).toHaveText(["/concise:concise"]);
  // 換行後，只能寫在開頭的 /compact 不列
  await box.press("Shift+Enter");
  await box.pressSequentially("再 /");
  await expect(menu.getByRole("option")).toHaveCount(3);
  await box.pressSequentially("simplify");
  await expect(marks).toHaveCount(2);
  // 名稱已經打完：Enter 直接送出
  await box.press("Enter");
  const said = page.locator(".ch-bubble").first();
  await expect(said).toContainText("改好這段後用/concise:concise");
  await expect(said.locator(".ch-skill")).toHaveText(["/concise:concise", "/simplify"]);
  // 回到前面插入：後面的文字與游標不變
  const next = page.getByRole("textbox", { name: "下一句" });
  await next.fill("先，再送出");
  await next.press("Home");
  await next.press("ArrowRight");
  await next.pressSequentially("/simp");
  await expect(menu.getByRole("option")).toHaveText([/simplify/]);
  await next.press("Tab");
  await next.pressSequentially("一下");
  await expect(next).toHaveValue("先/simplify 一下，再送出");
});

test("句子中的選單不搶走 Enter 與上下鍵", async ({ page }) => {
  await login(page);
  await page.goto("/#/chats/new");
  const box = page.getByRole("textbox", { name: "第一句" });
  const menu = page.getByRole("listbox", { name: "流程與 Skill" });
  const caret = () => box.evaluate((e: HTMLTextAreaElement) => e.selectionStart);
  await box.fill("第一行有很多字\n/simplify\n最後");
  await box.evaluate((e: HTMLTextAreaElement) => e.setSelectionRange(7, 7));
  await box.press("ArrowDown");
  await box.press("ArrowDown");
  await box.press("ArrowDown");
  await expect.poll(caret).toBeGreaterThan(17);
  await expect(menu).toHaveCount(0);
  // 不是 Skill 的 `/字` 不換掉；只打了 `/` 也直接送出
  await box.fill("測 /review /");
  await expect(menu).toBeVisible();
  await box.press("Enter");
  await expect(page.locator(".ch-bubble").first()).toContainText("測 /review /");
});

test("標示與輸入框的文字對齊：折行、超過 10 行捲動時也一樣", async ({ page }) => {
  await login(page);
  await page.goto("/#/chats/new");
  const box = page.getByRole("textbox", { name: "第一句" });
  await box.fill(`${"很長的一句話 with words ".repeat(30)}\n${"行\n".repeat(12)}最後用 /simplify\n`);
  await expect(page.locator(".cmp-marks mark")).toHaveCount(1);
  const same = () =>
    page.locator(".cmp-text").evaluate((e) => {
      const [m, t] = [e.querySelector(".cmp-marks")!, e.querySelector("textarea")!];
      return { h: m.scrollHeight - t.scrollHeight, w: m.clientWidth - t.clientWidth, top: m.scrollTop - t.scrollTop, long: t.scrollHeight > t.clientHeight };
    });
  await box.evaluate((e) => e.scrollTo(0, 9999));
  await expect.poll(same).toEqual({ h: 0, w: 0, top: 0, long: true });
});

/** 擋下送出：`release` 讓它繼續，`fail` 為 true 時回 503 */
async function hold(page: Page, url: string) {
  const ids: string[] = [];
  const h = { ids, fail: false, release: () => {} };
  await page.route(url, async (r) => {
    ids.push(r.request().postDataJSON().request);
    if (h.fail) return r.fulfill({ status: 503, json: { error: "uran core is not connected" } });
    await new Promise<void>((ok) => (h.release = ok));
    await r.continue();
  });
  return h;
}

test("送出就顯示在對話裡並標送出中，可以接著送下一則；送到後換成伺服器的內容", async ({ page }) => {
  await login(page);
  const start = await hold(page, "**/api/chats/start");
  await page.goto("/#/chats/new");
  const first = page.getByRole("textbox", { name: "第一句" });
  await first.fill("加上匯出");
  await first.press("Enter");
  const out = page.locator(".ch-out");
  await expect(out).toContainText("加上匯出");
  await expect(out.getByRole("img", { name: "送出中" })).toBeVisible();
  await expect(first).toHaveValue("");
  start.release();
  await page.getByRole("button", { name: "允許", exact: true }).click();
  await expect(page.getByText("回合結束，等你的下一句")).toBeVisible();
  await expect(out).toHaveCount(0);

  const send = await hold(page, "**/api/chats/send");
  const box = page.getByRole("textbox", { name: "下一句" });
  const bubbles = page.locator(".ch-bubble");
  const n = await bubbles.count();
  await box.fill("第二句");
  await box.press("Enter");
  await expect(out).toContainText("第二句");
  await expect(bubbles).toHaveCount(n + 1);
  await expect(page.getByText("回合結束，等你的下一句")).toHaveCount(0);
  await box.fill("第三句");
  await box.press("Enter");
  await expect(out).toHaveCount(2);
  expect(send.ids).toHaveLength(1);
  send.release();
  await expect.poll(() => send.ids.length).toBe(2);
  send.release();
  await expect(out).toHaveCount(0);
  await expect(page.getByText("第二句", { exact: true })).toHaveCount(1);
  await expect(page.getByText("第三句", { exact: true })).toHaveCount(1);
});

test("送出失敗：留在對話裡，重試用同一個編號；換頁回來還在，附加的檔案一起取回", async ({ page }) => {
  const box = await waiting(page);
  await page.getByRole("button", { name: "允許", exact: true }).click();
  await expect(page.getByText("回合結束，等你的下一句")).toBeVisible();
  const send = await hold(page, "**/api/chats/send");
  send.fail = true;
  await page.locator("form.cmp input[type=file]").setInputFiles({ name: "log.txt", mimeType: "text/plain", buffer: Buffer.from("x") });
  await box.fill("看這個");
  await box.press("Enter");
  const out = page.locator(".ch-out");
  await expect(out.getByRole("alert")).toContainText("沒有送出");
  await expect(out).toContainText("log.txt");
  await out.getByRole("button", { name: "重試" }).click();
  await expect.poll(() => send.ids.length).toBe(2);
  expect(send.ids[1]).toBe(send.ids[0]);
  await expect(out.getByRole("alert")).toBeVisible();
  const chat = page.url();
  await page.goto("/#/tasks");
  await expect(page.locator("main h1")).toHaveText("任務");
  await page.goto(chat);
  await out.getByRole("button", { name: "取回" }).click();
  await expect(box).toHaveValue("看這個");
  await expect(page.getByRole("list", { name: "要附加的檔案" })).toContainText("log.txt");
  send.fail = false;
  await box.press("Enter");
  await expect.poll(() => send.ids.length).toBe(3);
  expect(send.ids[2]).not.toBe(send.ids[0]);
  send.release();
  await expect(out).toHaveCount(0);
  await expect(page.locator(".ch-bubble").last()).toContainText("看這個");
});

test("沒送出的訊息：關閉或重新整理前由瀏覽器詢問；換頁不問", async ({ page }) => {
  const box = await waiting(page);
  await page.getByRole("button", { name: "允許", exact: true }).click();
  await expect(page.getByText("回合結束，等你的下一句")).toBeVisible();
  const send = await hold(page, "**/api/chats/send");
  send.fail = true;
  await box.fill("沒送到");
  await box.press("Enter");
  await expect(page.locator(".ch-out [role=alert]")).toBeVisible();
  const asked: string[] = [];
  page.on("dialog", (d) => (asked.push(d.type()), void d.accept()));
  await page.goto("/#/tasks");
  await expect(page.locator("main h1")).toHaveText("任務");
  expect(asked).toEqual([]);
  await page.reload();
  expect(asked).toEqual(["beforeunload"]);
});
