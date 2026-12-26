// Artifact 與專案網站：對話中的連結與卡片、Modal、留言與選方案、外部連結 (docs/web/artifacts.md)。隔離的 header 由 titania 的測試確認

import { chromium, expect, test, type Page } from "@playwright/test";
import { track } from "./settle";

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

const SHOTS = (globalThis as { process?: { env: Record<string, string | undefined> } }).process?.env.SHOTS;
const shot = async (page: Page, name: string) => void (SHOTS && (await page.screenshot({ path: `${SHOTS}/${name}.png` })));
const ID = (n: number) => `a0000000-0000-4000-8000-00000000000${n}`;
const put = (page: Page, data: object) => page.request.post("/__e2e/artifact", { data });

async function open(page: Page, width = 1440) {
  await page.setViewportSize({ width, height: 900 });
  track(page);
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  const { id } = (await (await page.request.get("/__e2e/images")).json()) as { id: string };
  await page.goto(`/#/chats/${id}`);
  await expect(page.getByText("這是目前的登入頁。")).toBeVisible();
  return id;
}
const modal = (page: Page) => page.getByRole("dialog", { name: "Artifact" });
const frameOf = (page: Page) => modal(page).frameLocator("iframe");

const PAGE = `<!doctype html><link rel=stylesheet href="css/a.css"><script type=module>import {n} from "./js/a.js"; document.getElementById("n").textContent = n;</script>
<h1 id=top>匯出</h1><p id=n></p><img id=i src="img/1.svg" alt=圖><button onclick="this.textContent='按了'">匯出 CSV</button>
<a href="b.html#x">下一頁</a> <a href="c.md">說明</a> <a href="gone.html">不見了</a> <a href="data.json" download="d.json">資料</a> <a href="https://github.com/puckwang/uran?a=1" target=_blank>原始碼</a> <iframe src="sub.html" title=子頁></iframe><div style="height:1500px"></div><h2 id=b>方案 B</h2>`;
const FILES = {
  "index.html": PAGE,
  "css/a.css": `@import "b.css"; h1{color:rgb(1,2,3)}`,
  "css/b.css": `body{background:rgb(250,240,230)} #n{background:url(../img/1.svg)}`,
  "js/a.js": `import {two} from "./b.js"; export const n = two + 1;`,
  "js/b.js": `export const two = 2;`,
  "img/1.svg": `<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="40" height="30" fill="#cfe2ff"/></svg>`,
  "data.json": `{"n":7}`,
  "c.md": "# 說明頁\n\n[回去](index.html)",
  "sub.html": `<p id=s>子頁</p><script>fetch("data.json").catch(()=>{s.textContent="擋下"})</script>`,
  "b.html": `<h1>第二頁</h1><p id=j></p><script>fetch("./data.json").then(r=>r.json()).then(d=>{j.textContent="資料 "+d.n})</script><div style="height:1500px"></div><p id=x>到這裡</p>`,
};

test("對話中的連結：打開 Modal、捲到指定的位置、頁面用到的檔案都在、別頁與外部連結", async ({ page }) => {
  await open(page);
  await put(page, { id: ID(2), title: "匯出頁提案", files: FILES, say: `做好了，看 [匯出頁提案](artifact:${ID(2)}@1#b)，[舊的](artifact:!missing) 不見了。` });
  await expect(page.getByTitle("找不到這個檔案，或不在 Agent 的資料夾裡")).toHaveText("舊的");
  await expect(page.getByRole("button", { name: "舊的" })).toHaveCount(0);
  await page.getByRole("button", { name: "匯出頁提案" }).click();
  const f = frameOf(page);
  await expect(f.locator("#b")).toBeInViewport();
  await expect(f.locator("#n")).toHaveText("3");
  await expect(f.getByRole("heading", { name: "匯出" })).toHaveCSS("color", "rgb(1, 2, 3)");
  await expect(f.locator("body")).toHaveCSS("background-color", "rgb(250, 240, 230)");
  expect(await f.locator("#i").evaluate((e: HTMLImageElement) => e.naturalWidth)).toBe(40);
  await expect(f.frameLocator("iframe").locator("#s")).toBeVisible();
  await f.getByRole("button", { name: "匯出 CSV" }).click();
  await expect(f.getByRole("button", { name: "按了" })).toBeVisible();

  // 外部連結：先看到完整的網址，按確認才開
  await f.getByRole("link", { name: "原始碼" }).click();
  const ask = page.getByRole("dialog", { name: "開啟外部網站" });
  await expect(ask).toContainText("https://github.com/puckwang/uran?a=1");
  await shot(page, "link");
  await ask.getByRole("button", { name: "取消" }).click();
  expect(page.context().pages()).toHaveLength(1);
  await page.context().route("https://github.com/**", (r) => r.fulfill({ body: "ok" }));
  await f.getByRole("link", { name: "原始碼" }).click();
  const popup = page.context().waitForEvent("page");
  await ask.getByRole("button", { name: "開啟" }).click();
  expect(await (await popup).evaluate(() => window.opener)).toBeNull();
  await (await popup).close();

  // 同一份的別頁
  await f.getByRole("link", { name: "下一頁" }).click();
  await expect(f.locator("#x")).toBeInViewport();
  await expect(f.locator("#j")).toHaveText("資料 7");
  await page.getByRole("button", { name: "回到 index.html" }).click();
  await expect(f.getByRole("heading", { name: "匯出" })).toBeVisible();

  // 別種格式的頁照它自己的種類；打不開的留在原頁；資料可以下載
  await f.getByRole("link", { name: "不見了" }).click();
  await expect(f.locator("#n")).toHaveText("3");
  const json = page.waitForEvent("download");
  await f.getByRole("link", { name: "資料" }).click();
  expect((await json).suggestedFilename()).toBe("d.json");
  await f.getByRole("link", { name: "說明" }).click();
  await expect(f.getByRole("heading", { name: "說明頁" })).toBeVisible();
  await f.getByRole("link", { name: "回去" }).click();
  await expect(f.locator("#n")).toHaveText("3");

  const download = page.waitForEvent("download");
  await modal(page).getByRole("button", { name: "下載" }).click();
  expect((await download).suggestedFilename()).toBe("index.html.zip");
  // Esc：焦點在頁面裡也能關
  await f.locator("h1").click();
  await page.keyboard.press("Escape");
  await expect(modal(page)).toHaveCount(0);
  await expect(page.getByRole("button", { name: "匯出頁提案" })).toBeFocused();
});

test("留言與選方案：和輸入框的文字一次送出，關掉再開還在；交新版時先問", async ({ page }) => {
  await open(page);
  const sent: Record<string, unknown>[] = [];
  page.on("request", (r) => r.url().endsWith("/api/chats/send") && sent.push(r.postDataJSON() as Record<string, unknown>));
  await put(page, { id: ID(3), title: "匯出方案", waiting: true, options: ["A 對話框", "B 分頁"], recommended: "B 分頁", files: FILES, say: `選一個：[匯出方案](artifact:${ID(3)}@1)` });
  await page.getByRole("button", { name: "匯出方案" }).click();
  const m = modal(page);
  const f = frameOf(page);
  await expect(f.locator("#n")).toHaveText("3");
  // 右邊是同一個輸入框
  await expect(m.getByRole("textbox", { name: "下一句" })).toBeVisible();
  await expect(m.getByRole("button", { name: "送出", exact: true })).toBeDisabled();

  await m.getByRole("button", { name: "留言" }).click();
  await f.getByRole("button", { name: "匯出 CSV" }).click();
  // 留言時頁面的按鈕不會動作
  await expect(f.getByRole("button", { name: "按了" })).toHaveCount(0);
  const write = m.getByRole("form", { name: "留言" });
  await expect(write).toContainText("「匯出 CSV」button");
  await shot(page, "write");
  await page.keyboard.type("放右邊");
  await page.keyboard.press("Enter");
  await f.locator("#i").click({ position: { x: 20, y: 15 } });
  await page.keyboard.type("換掉");
  await page.keyboard.press("Escape");
  await expect(write).toHaveCount(0);
  await expect(m).toBeVisible();
  await f.locator("#i").click({ position: { x: 20, y: 15 } });
  await page.keyboard.type("換成新的圖");
  await write.getByRole("button", { name: "加入" }).click();
  const notes = m.getByRole("list", { name: "還沒送出的留言" });
  await expect(notes.getByRole("listitem")).toHaveCount(2);
  await expect(notes).toContainText(/\(左 50%、上 (47|50)%\)/);
  await m.getByRole("button", { name: /B 分頁/ }).click();
  await expect(m.getByRole("button", { name: "送出選擇和 2 則留言" })).toBeEnabled();
  await shot(page, "notes");

  // 交了新版：還有沒送的，先問
  await put(page, { id: ID(3), version: 2, files: { ...FILES, "index.html": PAGE.replace("匯出</h1>", "匯出 2</h1>") } });
  await expect(m.getByText("Agent 交了第 2 版。")).toBeVisible({ timeout: 15_000 });
  await expect(f.getByRole("heading", { name: "匯出", exact: true })).toBeVisible();

  await m.getByRole("button", { name: "關閉", exact: true }).click();
  await page.getByRole("button", { name: "匯出方案" }).click();
  await expect(notes.getByRole("listitem")).toHaveCount(2);
  await notes.getByRole("button", { name: "刪除第 1 則留言" }).click();
  await m.getByRole("textbox", { name: "下一句" }).fill("先做這個");
  await m.getByRole("button", { name: "送出選擇和 1 則留言" }).click();
  await expect.poll(() => sent.length).toBe(1);
  expect(sent[0]).toMatchObject({ artifact: { id: ID(3), choice: "B 分頁" }, text: expect.stringMatching(/^「匯出方案」 第 1 版：選「B 分頁」\n1\. 「圖」img#i \(左 50%、上 \d+%\)：換成新的圖\n\n先做這個$/) });
  await expect(notes).toHaveCount(0);
  await expect(m.getByRole("textbox", { name: "下一句" })).toHaveValue("");
  await expect(m.getByText("上次選的")).toBeVisible({ timeout: 15_000 });
});

test("點清單中的留言：回到寫的那一版那一頁；之後換頁不再捲到那裡", async ({ page }) => {
  await open(page);
  await put(page, { id: ID(3), title: "報告", files: FILES, say: `[報告](artifact:${ID(3)}@1)` });
  await page.getByRole("button", { name: "報告", exact: true }).click();
  const m = modal(page);
  const f = frameOf(page);
  await f.getByRole("link", { name: "下一頁" }).click();
  await m.getByRole("button", { name: "留言" }).click();
  await f.getByText("到這裡").click();
  await expect(m.getByRole("textbox", { name: "留言的內容" })).toBeFocused();
  await page.keyboard.type("改這裡");
  await page.keyboard.press("Enter");
  await put(page, { id: ID(3), version: 2, files: FILES });
  await expect(m.getByRole("list", { name: "還沒送出的留言" })).toContainText("改這裡");
  await m.getByRole("button", { name: "先看第 2 版" }).click({ timeout: 15_000 });
  await expect(f.locator("#n")).toHaveText("3");
  await m.getByRole("list", { name: "還沒送出的留言" }).getByRole("button", { name: /改這裡/ }).first().click();
  await expect(f.getByRole("heading", { name: "第二頁" })).toBeAttached();
  await expect(f.locator("#x")).toBeInViewport();
  await expect(m.locator(".ar-ver")).toContainText("第 1 版");
  await page.getByRole("button", { name: "回到 index.html" }).click();
  await expect(f.locator("#n")).toHaveText("3");
  await expect(f.getByRole("heading", { name: "匯出" })).toBeInViewport();
});

test("兩張圖：並排與拖曳對照；頁面不能蓋過留言的規則", async ({ page }) => {
  await open(page);
  const svg = (c: string) => ({ [`${c}.svg`]: `<svg xmlns="http://www.w3.org/2000/svg" width="400" height="240"><rect width="400" height="240" fill="${c}"/></svg>` });
  await put(page, { id: ID(4), title: "前後對照", kind: "image", labels: ["現在", "改後"], files: { "red.svg": svg("red")["red.svg"], "blue.svg": svg("blue")["blue.svg"] }, say: `[前後對照](artifact:${ID(4)}@1)` });
  await page.getByRole("button", { name: "前後對照" }).click();
  const f = frameOf(page);
  await expect(f.getByRole("figure")).toHaveCount(2);
  await expect(f.getByText("改後").first()).toBeVisible();
  await f.getByRole("button", { name: "拖曳對照" }).click();
  await f.getByRole("slider").fill("30");
  expect(await f.locator(".drag").evaluate((e) => e.style.getPropertyValue("--at"))).toBe("30%");
  await shot(page, "compare");
});

test("Artifacts 頁與待辦：等你選的在前，點了用同一個 Modal；關掉功能時不列", async ({ page }) => {
  await open(page);
  await put(page, { id: ID(5), title: "報告", files: { "r.html": "<h1>報告</h1>" } });
  await put(page, { id: ID(6), title: "配色", waiting: true, options: ["深", "淺"], files: { "c.html": "<h1>配色</h1>" } });
  await put(page, { id: ID(7), title: "流程圖", kind: "mermaid", files: { "f.mmd": "graph LR\nA-->B" } });
  await page.getByRole("link", { name: "Artifacts" }).click();
  const rows = page.locator("tbody tr");
  await expect(rows).toHaveCount(3);
  await expect(rows.first()).toContainText("配色");
  await expect(rows.first()).toContainText("等你選");
  await shot(page, "all");
  await page.getByPlaceholder("名稱、檔名或對話").fill("f.mmd");
  await expect(rows).toHaveCount(1);
  await page.goto("/#/approvals?show=ask");
  await page.getByRole("region", { name: "配色" }).getByRole("button", { name: "選一個" }).click();
  await expect(frameOf(page).getByRole("heading")).toHaveText("配色");
  await expect(modal(page).getByRole("button", { name: "都要再改" })).toBeVisible();
});

test("390px：頁面與對話一次看一邊，點的路徑也用 Modal", async ({ page }) => {
  await open(page, 390);
  await put(page, { id: ID(8), title: "很長的標題".repeat(8), files: FILES, say: `[看這個](artifact:${ID(8)}@1)，檔案在 /workspace/main/out/index.html 與 /workspace/main/out/secret.html` });
  await page.getByRole("button", { name: "看這個" }).click();
  const m = modal(page);
  await expect(frameOf(page).locator("#n")).toHaveText("3");
  await expect(m.getByRole("textbox", { name: "下一句" })).toBeHidden();
  await shot(page, "m-page");
  await m.getByRole("button", { name: "留言" }).click();
  await frameOf(page).getByRole("heading", { name: "匯出" }).click();
  await page.keyboard.type("字大一點");
  await shot(page, "m-write");
  await m.getByRole("button", { name: "加入" }).click();
  await m.getByRole("button", { name: "對話", exact: true }).click();
  await expect(m.getByRole("button", { name: "送出 1 則留言" })).toBeInViewport({ ratio: 1 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
  expect(await m.evaluate((e) => e.scrollWidth)).toBeLessThanOrEqual(390);
  await page.waitForTimeout(SHOTS ? 300 : 0);
  await shot(page, "m-chat");
  await m.getByRole("button", { name: "關閉", exact: true }).click();
  await page.getByRole("button", { name: "開啟 /workspace/main/out/index.html" }).click();
  await expect(frameOf(page).getByRole("heading")).toHaveText("/workspace/main/out/index.html");
});

test("瀏覽器擋不住對外連線時只顯示靜態內容；連不上網域時說明怎麼處理", async ({ page }) => {
  await page.request.get("/__e2e/artifact-open");
  await open(page);
  await put(page, { id: ID(9), title: "提案", files: FILES, say: `[提案](artifact:${ID(9)}@1)` });
  await page.getByRole("button", { name: "提案", exact: true }).click();
  const m = modal(page);
  const f = frameOf(page);
  await expect(m).toContainText("只顯示靜態內容");
  await expect(f.getByRole("heading", { name: "匯出" })).toHaveCSS("color", "rgb(1, 2, 3)");
  await f.getByRole("button", { name: "匯出 CSV" }).click();
  await expect(f.getByRole("button", { name: "匯出 CSV" })).toBeVisible();
  // 連結與留言照樣能用
  await f.getByText("原始碼").click();
  await expect(page.getByRole("dialog", { name: "開啟外部網站" })).toContainText("https://github.com/puckwang/uran?a=1");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog", { name: "開啟外部網站" })).toHaveCount(0);
  await f.getByText("下一頁").click();
  await expect(f.getByRole("heading", { name: "第二頁" })).toBeVisible();
  await m.getByRole("button", { name: "留言" }).click();
  await f.getByRole("heading", { name: "第二頁" }).click();
  await expect(m.getByRole("form", { name: "留言" })).toContainText("「第二頁」h1");
  await m.getByRole("button", { name: "關閉", exact: true }).click();

  await page.route("http://uran-artifact.localhost:*/**", (r) => r.abort());
  await page.getByRole("button", { name: "提案", exact: true }).click();
  await expect(m).toContainText("連不上 Artifact 的網域", { timeout: 15_000 });
  await page.unroute("http://uran-artifact.localhost:*/**");
  await m.getByRole("button", { name: "重試" }).click();
  await expect(f.getByRole("heading", { name: "匯出" })).toBeVisible();
});

test("專案網站：由卡片打開、換網址、手機寬度、操作前提醒，關掉就交還", async ({ page }) => {
  await open(page);
  const sent: unknown[] = [];
  page.on("request", (r) => /\/browser\/(go|hold)$/.test(r.url()) && sent.push({ ...(r.postDataJSON() as object), id: undefined }));
  await page.request.get("/__e2e/artifact?site=5173/orders?id=3");
  await page.getByRole("button", { name: /localhost:5173\/orders/ }).click();
  const m = page.getByRole("dialog", { name: "專案網站" });
  const url = m.getByRole("textbox", { name: "網站的 port 與路徑" });
  await expect(url).toHaveValue("5173/orders?id=3");
  await expect(m.getByRole("button", { name: "放大專案網站" })).toBeVisible();
  await expect(m.getByRole("textbox", { name: "下一句" })).toBeVisible();
  // 沒有改就按 Enter：不重新前往
  await url.press("Enter");
  await url.fill("example.com");
  await expect(url).toHaveAttribute("aria-invalid", "true");
  await url.fill("http://localhost:5173/cart");
  await page.keyboard.press("Enter");
  await expect.poll(() => sent.length).toBe(1);
  await url.blur();
  await expect(url).toHaveValue("5173/cart");
  await m.getByRole("button", { name: "手機" }).click();
  await expect(m.getByRole("button", { name: "手機" })).toHaveAttribute("aria-pressed", "true");
  await m.getByRole("button", { name: "重新載入" }).click();
  await expect.poll(() => sent).toEqual([{ site: "5173/cart" }, { phone: true }, {}]);
  await shot(page, "site");
  await m.getByRole("button", { name: "操作", exact: true }).click();
  const ask = page.getByRole("dialog", { name: "操作專案網站" });
  await expect(ask).toContainText("只用測試帳號");
  await ask.getByRole("button", { name: "操作" }).click();
  await expect(m).toContainText("你在操作這個網站");
  await m.getByRole("button", { name: "關閉", exact: true }).click();
  await expect.poll(() => sent.slice(3)).toEqual([{ hold: true, site: true }, { hold: false, site: true }]);
});

/** 一般的瀏覽器：預先連線在無痕視窗不會發生 */
async function real(info: { project: { use: { launchOptions?: object; baseURL?: string } } }) {
  const { launchOptions, baseURL } = info.project.use;
  const context = await chromium.launchPersistentContext("", { ...launchOptions, ...(baseURL && { baseURL }) });
  const page = await context.newPage();
  const leaks = async () => Number(await (await page.request.get("/__e2e/leaks")).text());
  return { context, page, leaks };
}
const outside = (page: Page) => `http://leak.localhost:${Number(new URL(page.url()).port) + 9}/`;

test("只顯示靜態內容時，藏在別的標籤、子頁或檔案裡的預先連線也連不出去", async ({}, info) => {
  const { context, page, leaks } = await real(info);
  await page.request.get("/__e2e/artifact-open");
  await open(page);
  const before = await leaks();
  const out = outside(page);
  const link = `<link rel="preconnect" href="${out}">`;
  const html = `${link}<h1>ok</h1><a id="go" HREF="${out}" ping="${out}" download>go</a><img src="${out}"><meta http-equiv="refresh" content="0;url=${out}">
    <svg width="90" height="20"><a><set attributeName="href" to="${out}"/><animate attributeName="xlink:href" values="${out}"/><text y="15">svg</text></a></svg>
    <div><template shadowrootmode="open">${link}</template></div>
    <noscript><!-- </noscript>${link}<script src="${out}"></script> --></noscript>
    <svg><style><!--</style>${link}--></style></svg>
    <iframe src="sub.html"></iframe><link rel=stylesheet href="a.css">
    <math><mtext><table><mglyph><style><!--</style><img title="--&gt;${link.replaceAll('"', "&quot;")}"></table></math>`;
  await put(page, { id: ID(1), title: "報告", files: { "a.html": html, "sub.html": `${link}<img src="${out}">`, "a.css": `@import "${out}"; h1{background:url(${out})} </style>${link}` }, say: `[報告](artifact:${ID(1)}@1)` });
  await page.getByRole("button", { name: "報告", exact: true }).click();
  const frame = frameOf(page);
  await expect(frame.getByRole("heading", { name: "ok" })).toBeVisible();
  await page.waitForTimeout(500);
  await frame.getByText("go", { exact: true }).click();
  await page.getByRole("dialog", { name: "開啟外部網站" }).getByRole("button", { name: "取消" }).click();
  await frame.getByText("svg", { exact: true }).click();
  await page.waitForTimeout(700);
  expect((await leaks()) - before).toBe(0);
  // 對照：沒有清理時數得到
  await page.evaluate((href) => document.head.append(Object.assign(document.createElement("link"), { rel: "preconnect", href })), out);
  await expect.poll(leaks).toBeGreaterThan(before);
  await context.close();
});

test("可以執行 script 時，以 download 或修飾鍵按的連結也連不出去", async ({}, info) => {
  const { context, page, leaks } = await real(info);
  await open(page);
  const before = await leaks();
  const saved: string[] = [];
  page.on("download", (d) => saved.push(d.url()));
  // 在自己的監聽擋下 uran 的處理，由瀏覽器決定是下載、開新分頁還是換頁
  const link = (attrs: string) => `<a id=go href="${outside(page)}x" ${attrs}>go</a>`;
  const stop = `go.addEventListener("click", (e) => e.stopImmediatePropagation());`;
  const press = (key: string) => `go.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, composed: true, view: window, ${key} }));`;
  const tries = ["", "altKey: true", "ctrlKey: true", "metaKey: true", "shiftKey: true"].flatMap((k) =>
    ["download=x", "", "target=_blank"].map((a) => `${link(a)}<script>${stop}onload = () => { parent.postMessage("ran", "*"); ${press(k)} }</script>`),
  );
  const run = `<h1>try</h1><p id=ran></p><body><script>onmessage = (e) => { if (e.data === "ran") ran.textContent += "1"; };
    for (const h of ${JSON.stringify(tries).replaceAll("</", "<\\/")}) { const f = document.createElement("iframe"); f.srcdoc = h; document.body.append(f); }</script>`;
  await put(page, { id: ID(1), title: "報告", files: { "a.html": run }, say: `[報告](artifact:${ID(1)}@1)` });
  await page.getByRole("button", { name: "報告", exact: true }).click();
  await expect(frameOf(page).locator("#ran")).toHaveText("1".repeat(tries.length));
  await page.waitForTimeout(1500);
  expect((await leaks()) - before).toBe(0);
  await modal(page).getByRole("button", { name: "關閉", exact: true }).click();
  // 使用者真的按下去，帶修飾鍵或用中鍵也一樣。Alt 是瀏覽器自己的「下載連結」，同右鍵選單，擋不住 (docs/security.md)
  const clicks = [{}, { modifiers: ["Control"] }, { modifiers: ["Meta"] }, { modifiers: ["Shift"] }, { button: "middle" }] as const;
  for (const [i, how] of clicks.entries()) {
    await put(page, { id: ID(i + 2), title: `第${i}份`, files: { "a.html": `${link("")}<script>${stop}</script>` }, say: `[第${i}份](artifact:${ID(i + 2)}@1)` });
    await page.getByRole("button", { name: `第${i}份`, exact: true }).click();
    await frameOf(page).getByText("go").click({ ...(how as object), noWaitAfter: true });
    await page.waitForTimeout(700);
    await modal(page).getByRole("button", { name: "關閉", exact: true }).click();
  }
  expect((await leaks()) - before).toBe(0);
  expect(saved).toEqual([]);
  expect(context.pages().filter((p) => p.url().includes("leak"))).toHaveLength(0);
  await context.close();
});

test("可以執行 script 時，子頁、worker、data: 的 module 與連結也連不出去，讀不到 uran", async ({}, info) => {
  const { context, page, leaks } = await real(info);
  await open(page);
  const before = await leaks();
  const out = outside(page);
  const uran = new URL(page.url()).origin;
  const tries = (who: string) => `
    const o = ${JSON.stringify(out)}, u = ${JSON.stringify(uran)}, who = ${JSON.stringify(who)};
    const say = (k, v) => (window.top === window ? 0 : parent).postMessage?.({ got: who + k + v }, "*");
    const t = (k, f) => { try { Promise.resolve(f()).then((r) => r && say(k, "ok"), () => {}); } catch {} };
    t("fetch", () => fetch(o, { mode: "no-cors" }));
    t("fetch-uran", () => fetch(u + "/api/session", { mode: "no-cors" }));
    t("beacon", () => void navigator.sendBeacon?.(o, "x"));
    t("ws", () => void new WebSocket(o.replace("http", "ws")));
    t("es", () => void new EventSource(o));
    t("import", () => import(o + "x.js"));
    t("parent", () => parent.document.title);
    t("cookie", () => document.cookie);
    t("storage", () => localStorage.length + 1);
    t("worker", () => new Promise((r) => { const w = new Worker("data:text/javascript," + encodeURIComponent("fetch('" + o + "',{mode:'no-cors'}).then(()=>postMessage(1))")); w.onmessage = () => r(1); }));
    t("rtc", async () => { const p = new RTCPeerConnection({ iceServers: [{ urls: "stun:leak.localhost:" + new URL(o).port + "?transport=tcp" }, { urls: "turn:leak.localhost:" + new URL(o).port + "?transport=tcp", username: "a", credential: "b" }] }); p.createDataChannel("x"); await p.setLocalDescription(); });
    for (const rel of ["preconnect", "dns-prefetch", "prefetch", "preload", "stylesheet", "modulepreload"]) document.head.append(Object.assign(document.createElement("link"), { rel, href: o, as: "script" }));
    for (const tag of ["img", "video", "iframe", "embed", "script"]) document.body.append(Object.assign(document.createElement(tag), { src: o }));
    t("open", () => window.open(o));
    t("top", () => { top.location = o; });
    t("self", () => { const f = document.createElement("iframe"); f.srcdoc = "<link rel=preconnect href='" + o + "'><img src='" + o + "'><script>fetch('" + o + "',{mode:'no-cors'})</" + "script>"; document.body.append(f); });`;
  const files = {
    "a.html": `<h1>try</h1><p id=m></p><iframe src="sub.html"></iframe><script type=module src="m.js"></script><body><script>window.onmessage = (e) => { if (e.data?.got) m.textContent += e.data.got + " "; };${tries("page ")}</script>`,
    "sub.html": `<body><p>sub</p><script>${tries("sub ")}</script>`,
    "m.js": tries("module "),
  };
  await put(page, { id: ID(1), title: "報告", files, say: `[報告](artifact:${ID(1)}@1)` });
  await page.getByRole("button", { name: "報告", exact: true }).click();
  const frame = frameOf(page);
  await expect(frame.getByRole("heading", { name: "try" })).toBeVisible();
  await page.waitForTimeout(3000);
  expect((await leaks()) - before).toBe(0);
  await expect(frame.locator("#m")).toHaveText("");
  // uran 的頁面還在，也沒有多開視窗
  await expect(modal(page)).toBeVisible();
  expect(new URL(page.url()).origin).toBe(uran);
  expect(context.pages().filter((p) => p.url().includes("leak"))).toHaveLength(0);
  await page.evaluate((href) => document.head.append(Object.assign(document.createElement("link"), { rel: "preconnect", href })), out);
  await expect.poll(leaks).toBeGreaterThan(before);
  await context.close();
});
