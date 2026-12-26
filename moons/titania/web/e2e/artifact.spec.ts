// Artifact 與專案網站：對話中的卡片、旁邊的面板、選元素標註 (docs/web/artifacts.md)。隔離本身由 titania 的測試確認

import { chromium, expect, test, type Page } from "@playwright/test";
import { track } from "./settle";

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

const SHOTS = (globalThis as { process?: { env: Record<string, string | undefined> } }).process?.env.SHOTS;

async function open(page: Page) {
  await page.setViewportSize({ width: 1440, height: 900 });
  track(page);
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  const { id } = (await (await page.request.get("/__e2e/images")).json()) as { id: string };
  await page.goto(`/#/chats/${id}`);
  await expect(page.getByText("這是目前的登入頁。")).toBeVisible();
}

test("Artifact：由卡片打開、換版本、下載、選元素標註", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "對話操作" }).click();
  await page.getByRole("menuitemcheckbox", { name: "Artifact" }).click();
  const pane = page.getByRole("region", { name: "Artifact" });
  await expect(pane).toContainText("這段對話還沒有 Artifact");
  await page.request.get("/__e2e/artifact");
  await page.getByRole("button", { name: /訂單報告/ }).click();
  const frame = pane.frameLocator("iframe");
  await expect(frame.getByRole("heading")).toHaveText("訂單報告 1");
  // script 可以執行
  await frame.getByRole("button", { name: "試算" }).click();
  await expect(frame.getByRole("button", { name: "已試算" })).toBeVisible();

  // 選著最新版時跟著換；卡片指定的版本不跟
  await page.request.get("/__e2e/artifact?version=2");
  await expect(pane.getByRole("combobox", { name: "版本" })).toContainText("第 1 版");
  await pane.getByRole("combobox", { name: "版本" }).click();
  await page.getByRole("option", { name: "第 2 版 (最新)" }).click();
  await expect(frame.getByRole("heading")).toHaveText("訂單報告 2");
  await page.request.get("/__e2e/artifact?version=3");
  await expect(frame.getByRole("heading")).toHaveText("訂單報告 3");
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/ar-1.png` });

  const download = page.waitForEvent("download");
  await pane.getByRole("button", { name: "下載" }).click();
  expect((await download).suggestedFilename()).toBe("report.html");

  // 選元素：點在標題上，寫一句話
  const at = (await pane.locator("iframe").boundingBox())!;
  const h = (await frame.getByRole("heading").boundingBox())!;
  await pane.getByRole("button", { name: "標註" }).click();
  const dialog = page.getByRole("dialog", { name: "標註畫面" });
  await expect(dialog.getByRole("button", { name: "選元素" })).toHaveAttribute("aria-pressed", "true");
  const canvas = dialog.getByRole("img");
  const c = (await canvas.boundingBox())!;
  const scale = c.width / at.width;
  await page.mouse.click(c.x + (h.x - at.x + 30) * scale, c.y + (h.y - at.y + h.height / 2) * scale);
  await page.keyboard.type("字太大");
  await expect(dialog.getByRole("list", { name: "標記的說明" })).toContainText("h1「訂單報告 3」");
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/ar-2.png` });
  await dialog.getByRole("button", { name: "加入對話" }).click();
  await expect(page.getByRole("textbox", { name: "下一句" })).toHaveValue("訂單報告 (第 3 版) 的標註，元素名稱取自頁面：\n1. h1「訂單報告 3」：字太大\n");
  await expect(page.getByRole("list", { name: "要附加的檔案" })).toContainText("artifact.png");

  // 換到上方也看得到
  await pane.getByRole("button", { name: "移到對話上方" }).click();
  await expect(frame.getByRole("heading")).toHaveText("訂單報告 3");
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/ar-3.png` });
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(pane.locator("iframe")).toBeInViewport();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/ar-4.png` });
  await pane.getByRole("button", { name: "關閉 Artifact" }).click();
  await expect(pane).toHaveCount(0);
});

test("瀏覽器擋不住對外連線時只顯示靜態內容；連不上網域時說明怎麼處理", async ({ page }) => {
  await page.request.get("/__e2e/artifact-open");
  await open(page);
  await page.request.get("/__e2e/artifact");
  await page.getByRole("button", { name: /訂單報告/ }).click();
  const pane = page.getByRole("region", { name: "Artifact" });
  await expect(pane).toContainText("只顯示靜態內容");
  const frame = pane.frameLocator("iframe");
  await expect(frame.getByRole("heading")).toHaveText("訂單報告 1");
  await frame.getByRole("button", { name: "試算" }).click();
  await expect(frame.getByRole("button", { name: "試算", exact: true })).toBeVisible();
  await pane.getByRole("button", { name: "關閉 Artifact" }).click();

  await page.route("http://uran-artifact.localhost:*/**", (r) => r.abort());
  await page.getByRole("button", { name: /訂單報告/ }).click();
  await expect(pane).toContainText("連不上 Artifact 的網域", { timeout: 15_000 });
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/ar-5.png` });
  await page.unroute("http://uran-artifact.localhost:*/**");
  await pane.getByRole("button", { name: "重試" }).click();
  await expect(frame.getByRole("heading")).toHaveText("訂單報告 1");
});

test("專案網站：由卡片打開、換網址、手機寬度、操作前提醒", async ({ page }) => {
  await open(page);
  const sent: unknown[] = [];
  page.on("request", (r) => r.url().endsWith("/api/chats/browser/go") && sent.push(r.postDataJSON()));
  await page.request.get("/__e2e/artifact?site=5173/orders");
  await page.getByRole("button", { name: /localhost:5173\/orders/ }).click();
  const pane = page.getByRole("region", { name: "專案網站" });
  const url = pane.getByRole("textbox", { name: "網站的 port 與路徑" });
  await expect(url).toHaveValue("5173/orders");
  await expect(pane.locator("img")).toBeVisible();
  await url.fill("example.com");
  await expect(url).toHaveAttribute("aria-invalid", "true");
  await url.fill("http://localhost:5173/cart");
  await page.keyboard.press("Enter");
  await expect.poll(() => sent.length).toBe(1);
  await url.blur();
  await expect(url).toHaveValue("5173/cart");
  await pane.getByRole("button", { name: "手機" }).click();
  await expect(pane.getByRole("button", { name: "手機" })).toHaveAttribute("aria-pressed", "true");
  await pane.getByRole("button", { name: "重新載入" }).click();
  await expect.poll(() => sent.map((b) => ({ ...(b as object), id: undefined }))).toEqual([{ site: "5173/cart" }, { phone: true }, {}]);
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/site-1.png` });
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(pane.getByRole("button", { name: "關閉專案網站" })).toBeInViewport({ ratio: 1 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/site-2.png` });
  await pane.getByRole("button", { name: "操作" }).click();
  await expect(page.getByRole("dialog")).toContainText("只用測試帳號");
  await page.keyboard.press("Escape");
});

test("標註捲動過的頁面：黏住的表頭與捲動的程式碼畫在看到的位置", async ({ page }) => {
  await open(page);
  await page.request.get("/__e2e/artifact");
  const html = `<!doctype html><style>body{margin:0;height:4000px}#s{position:sticky;top:0;height:40px;background:rgb(255,0,0)}pre{margin:460px 0 0;width:200px;height:40px;overflow:auto}pre code{background:linear-gradient(90deg,rgb(0,0,255) 1000px,rgb(0,255,0) 1000px);font-size:20px}</style><div id=s></div><pre id=p><code>${"&nbsp;".repeat(300)}</code></pre><script>scrollTo(0,300);p.scrollLeft=1100</script>`;
  await page.route("**/api/chats/artifact?*", (r) => r.fulfill({ json: { data: btoa(html), parts: 1 } }));
  await page.getByRole("button", { name: /訂單報告/ }).click();
  const pane = page.getByRole("region", { name: "Artifact" });
  await expect(pane.frameLocator("iframe").locator("#s")).toBeInViewport();
  await pane.getByRole("button", { name: "標註" }).click();
  const canvas = page.getByRole("dialog", { name: "標註畫面" }).getByRole("img");
  const width = (await pane.locator("iframe").boundingBox())!.width - 2;
  const at = (x: number, y: number) => canvas.evaluate((c: HTMLCanvasElement, [px, py, w]) => [...c.getContext("2d")!.getImageData((px! * c.width) / w!, (py! * c.width) / w!, 1, 1).data.slice(0, 3)], [x, y, width]);
  // 表頭在最上面；程式碼 (頁面 500 px，捲了 300) 捲到綠色的部分
  await expect.poll(() => at(20, 20)).toEqual([255, 0, 0]);
  expect(await at(100, 212)).toEqual([0, 255, 0]);
});

test("網址保留參數；接手中換成別的面板就交還；讀取失敗可以重試", async ({ page }) => {
  await open(page);
  const sent: unknown[] = [];
  page.on("request", (r) => /\/browser\/(go|hold)$/.test(r.url()) && sent.push({ ...(r.postDataJSON() as object), id: undefined }));
  await page.request.get("/__e2e/artifact?site=5173/orders?id=3");
  await page.request.get("/__e2e/artifact");
  await page.getByRole("button", { name: /localhost:5173\/orders/ }).click();
  const site = page.getByRole("region", { name: "專案網站" });
  const url = site.getByRole("textbox", { name: "網站的 port 與路徑" });
  await expect(url).toHaveValue("5173/orders?id=3");
  // 沒有改就按 Enter：不重新前往
  await url.press("Enter");
  await site.getByRole("button", { name: "操作" }).click();
  await page.getByRole("dialog").getByRole("button", { name: /操作|接手/ }).click();
  await expect.poll(() => sent).toEqual([{ hold: true, site: true }]);
  // 移到上方只是換位置，不交還
  await site.getByRole("button", { name: "移到對話上方" }).click();
  await expect(url).toBeVisible();
  expect(sent.length).toBe(1);

  await page.route("**/api/chats/artifact?*", (r) => r.fulfill({ status: 500, json: { error: "disk" } }));
  await page.getByRole("button", { name: /訂單報告/ }).click();
  await expect.poll(() => sent).toEqual([{ hold: true, site: true }, { hold: false, site: true }]);
  const pane = page.getByRole("region", { name: "Artifact" });
  await expect(pane).toContainText("disk");
  await page.unroute("**/api/chats/artifact?*");
  await pane.getByRole("button", { name: "重試" }).click();
  await expect(pane.frameLocator("iframe").getByRole("heading")).toHaveText("訂單報告 1");
});

test("只顯示靜態內容時，藏在別的標籤裡的預先連線也連不出去", async ({}, info) => {
  // 預先連線在無痕視窗不會發生，所以另開一般的瀏覽器
  const { launchOptions, baseURL } = info.project.use;
  const context = await chromium.launchPersistentContext("", { ...launchOptions, ...(baseURL && { baseURL }) });
  const page = await context.newPage();
  await page.request.get("/__e2e/artifact-open");
  await open(page);
  await page.request.get("/__e2e/artifact");
  const out = `http://leak.localhost:${Number(new URL(page.url()).port) + 9}/`;
  const leaks = async () => Number(await (await page.request.get("/__e2e/leaks")).text());
  const link = `<link rel="preconnect" href="${out}">`;
  const html = `${link}<h1>ok</h1><a id="go" HREF="${out}" ping="${out}" download>go</a><img src="${out}"><meta http-equiv="refresh" content="0;url=${out}">
    <svg width="90" height="20"><a><set attributeName="href" to="${out}"/><animate attributeName="xlink:href" values="${out}"/><text y="15">svg</text></a></svg>
    <div><template shadowrootmode="open">${link}</template></div>
    <noscript><!-- </noscript>${link}<script src="${out}"></script> --></noscript>
    <svg><style><!--</style>${link}--></style></svg>
    <math><mtext><table><mglyph><style><!--</style><img title="--&gt;${link.replaceAll('"', "&quot;")}"></table></math>`;
  await page.route("**/api/chats/artifact?*", (r) => r.fulfill({ json: { data: btoa(html), parts: 1 } }));
  await page.getByRole("button", { name: /訂單報告/ }).click();
  const frame = page.getByRole("region", { name: "Artifact" }).frameLocator("iframe");
  await expect(frame.getByRole("heading", { name: "ok" })).toBeVisible();
  await page.waitForTimeout(500);
  expect(await leaks()).toBe(0);
  await frame.getByText("go", { exact: true }).click();
  await frame.getByText("svg", { exact: true }).click();
  await page.waitForTimeout(700);
  expect(await leaks()).toBe(0);
  // 對照：沒有清理時數得到
  await page.evaluate((href) => document.head.append(Object.assign(document.createElement("link"), { rel: "preconnect", href })), out);
  await expect.poll(leaks).toBeGreaterThan(0);
  await context.close();
});
