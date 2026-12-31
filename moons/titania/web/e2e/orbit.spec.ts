// 對話底部「執行中」的圖示 (docs/web/chats.md)：衛星由合成器播放、減少動態時不動、不撐高那一列

import { expect, test } from "@playwright/test";

const CHAT = "20000000-0000-4000-8000-000000000001";

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("執行中的圖示：只動 transform 與 opacity，減少動態時停住，顏色跟著主題", async ({ page, request }) => {
  await request.get("/__e2e/long?n=1");
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "no-preference" });
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  await page.goto(`/#/chats/${CHAT}`);
  const run = page.locator(".ch-run");
  const orbit = run.locator(".orbit");
  await expect(run).toHaveText("執行中");
  // 裝飾用：螢幕閱讀器只讀文字
  await expect(orbit).toHaveAttribute("aria-hidden", "true");
  expect((await run.boundingBox())!.height).toBeLessThanOrEqual(20);
  // 行星右緣到文字的距離 (不是圖示外框)：外框含衛星的軌道，看起來會離太遠
  const gap = await run.evaluate((e) => {
    const text = document.createRange();
    text.selectNodeContents(e);
    text.setStartAfter(e.querySelector(".orbit")!);
    const x = [...text.getClientRects()].filter((r) => r.width > 4).map((r) => r.left);
    return Math.min(...x) - e.querySelector(".orbit-ball")!.getBoundingClientRect().right;
  });
  expect(gap).toBeGreaterThan(6);
  expect(gap).toBeLessThan(12);

  // scrollbarColor：對話的捲軸淡出時繼承下來的，不是圖示自己的
  const animated = () =>
    orbit.evaluate((e) => {
      const props = e.getAnimations({ subtree: true }).flatMap((a) => (a.effect as KeyframeEffect).getKeyframes().flatMap((k) => Object.keys(k)));
      return [...new Set(props)].filter((k) => !["offset", "computedOffset", "easing", "composite", "scrollbarColor"].includes(k)).sort();
    });
  expect(await animated()).toEqual(["opacity", "transform"]);
  await page.emulateMedia({ reducedMotion: "reduce" });
  expect(await animated()).toEqual([]);

  const ball = () => orbit.locator(".orbit-ball").evaluate((e) => getComputedStyle(e).fill);
  const light = await ball();
  await page.emulateMedia({ colorScheme: "dark" });
  await expect.poll(ball).not.toBe(light);
  // 指定的主題優先於系統
  await page.evaluate(() => document.documentElement.setAttribute("data-theme", "light"));
  await expect.poll(ball).toBe(light);
});
