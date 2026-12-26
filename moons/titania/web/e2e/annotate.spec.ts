// 在瀏覽器畫面上標註，圖片放進輸入框，補上文字後送出

import { expect, test } from "@playwright/test";
import { track } from "./settle";

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

const SHOTS = (globalThis as { process?: { env: Record<string, string | undefined> } }).process?.env.SHOTS;

test("標註畫面：方框、箭頭、復原，加入對話後送出", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  track(page);
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  const { id } = (await (await page.request.get("/__e2e/images")).json()) as { id: string };
  // 假伺服器的畫面只有 32×20：換成 1280×800 的白底頁面
  const data = await page.evaluate(() => {
    const c = Object.assign(document.createElement("canvas"), { width: 1280, height: 800 });
    const g = c.getContext("2d")!;
    g.fillStyle = "#fff";
    g.fillRect(0, 0, 1280, 800);
    g.fillStyle = "#222";
    g.font = "32px sans-serif";
    g.fillText("訂單 #1042", 80, 90);
    g.fillStyle = "#2563eb";
    g.fillRect(960, 660, 200, 64);
    g.fillStyle = "#fff";
    g.fillText("送出", 1025, 703);
    return c.toDataURL("image/jpeg").split(",")[1];
  });
  const A = "A".repeat(32);
  const tabs = [{ id: A, url: "http://localhost:3000/orders", title: "訂單" }];
  let url = "http://localhost:3000/orders";
  await page.route("**/api/chats/browser?*", (r) => r.fulfill({ json: { seq: 5, open: true, tabs: [{ ...tabs[0], url }], shown: A, picked: false, held: false, holdable: true, width: 1280, height: 800, data } }));
  await page.route("**/api/chats/browser/elements", (r) => r.fulfill({ status: 409, json: { error: "the page did not report its elements" } }));
  await page.goto(`/#/chats/${id}`);
  await page.getByRole("button", { name: "對話操作" }).click();
  await page.getByRole("menuitemcheckbox", { name: "瀏覽器畫面" }).click();
  const pane = page.getByRole("region", { name: "瀏覽器畫面" });
  await expect(pane.locator("img")).toBeVisible();
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/an-1.png` });
  await pane.getByRole("button", { name: "標註" }).click();

  const dialog = page.getByRole("dialog", { name: "標註畫面" });
  const canvas = dialog.getByRole("img");
  await expect(canvas).toHaveAttribute("aria-label", /0 個標記/);
  // 整張看得到，比例不變 (圖片讀完才有大小)
  await expect.poll(async () => canvas.boundingBox().then((x) => x!.width / x!.height)).toBeCloseTo(1.6, 1);
  const b = (await canvas.boundingBox())!;
  expect(b.y + b.height).toBeLessThanOrEqual(900);
  const drag = async (x1: number, y1: number, x2: number, y2: number) => {
    const at = (x: number, y: number) => [b.x + (x / 1280) * b.width, b.y + (y / 800) * b.height] as const;
    await page.mouse.move(...at(x1, y1));
    await page.mouse.down();
    await page.mouse.move(...at(x2, y2), { steps: 5 });
    await page.mouse.up();
  };
  await drag(940, 640, 1180, 744);
  await dialog.getByRole("button", { name: "箭頭" }).click();
  await drag(500, 300, 250, 110);
  // 只點一下不算
  await drag(600, 600, 600, 600);
  await expect(canvas).toHaveAttribute("aria-label", /2 個標記/);
  await dialog.getByRole("button", { name: "畫筆" }).click();
  await drag(100, 500, 400, 600);
  await expect(canvas).toHaveAttribute("aria-label", /3 個標記/);
  await page.keyboard.press("Control+z");
  await expect(canvas).toHaveAttribute("aria-label", /2 個標記/);
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/an-2.png` });
  // 畫的時候 Agent 換了頁、畫面換位置：標記還在，寫的是按下標註時的那一頁
  url = "http://localhost:3000/checkout";
  await expect(page.getByText("localhost:3000/checkout")).toBeAttached();
  await page.setViewportSize({ width: 700, height: 900 });
  await expect(canvas).toHaveAttribute("aria-label", /2 個標記/);
  await page.setViewportSize({ width: 1440, height: 900 });
  await dialog.getByRole("button", { name: "加入對話" }).dblclick();

  // 輸入框有圖片與哪一頁，焦點在文字的最後
  await expect(dialog).toHaveCount(0);
  const input = page.getByRole("textbox", { name: "下一句" });
  await expect(input).toBeFocused();
  await expect(input).toHaveValue("localhost:3000/orders：");
  const files = page.getByRole("list", { name: "要附加的檔案" });
  await expect(files).toContainText("browser.png");
  await expect(files.getByRole("listitem")).toHaveCount(1);
  // 圖片含標記：方框的邊是洋紅，框外不變
  const color = await files.locator("img").evaluate(async (el: HTMLImageElement) => {
    await el.decode();
    const c = Object.assign(document.createElement("canvas"), { width: el.naturalWidth, height: el.naturalHeight });
    const g = c.getContext("2d")!;
    g.drawImage(el, 0, 0);
    const at = (x: number, y: number) => [...g.getImageData(x, y, 1, 1).data.slice(0, 3)];
    return { size: [c.width, c.height], edge: at(1060, 640), out: at(700, 640) };
  });
  expect(color.size).toEqual([1280, 800]);
  expect(color.edge[0]!).toBeGreaterThan(200);
  expect(color.edge[1]!).toBeLessThan(90);
  expect(color.out).toEqual([255, 255, 255]);
  await page.keyboard.type("1 這個按鈕太靠邊，2 標題要大一點");
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/an-3.png` });
  const sent = page.waitForRequest((r) => r.url().endsWith("/api/chats/send"));
  await page.keyboard.press("Enter");
  const body = (await sent).postDataJSON() as { text: string; files: string[] };
  expect(body.text).toBe("localhost:3000/orders：1 這個按鈕太靠邊，2 標題要大一點");
  expect(body.files).toHaveLength(1);

  // 窄螢幕也放得下
  await page.setViewportSize({ width: 390, height: 844 });
  await pane.getByRole("button", { name: "標註" }).click();
  const n = (await canvas.boundingBox())!;
  expect(n.x + n.width).toBeLessThanOrEqual(390);
  await expect(dialog.getByRole("button", { name: "加入對話" })).toBeInViewport();
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/an-4.png` });
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
});
