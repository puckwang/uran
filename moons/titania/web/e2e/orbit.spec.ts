// 對話底部「執行中」的圖示 (docs/web/chats.md)：依主題與減少動態換圖，每張圖都載得到

import { expect, test, type Page } from "@playwright/test";

const CHAT = "20000000-0000-4000-8000-000000000001";

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

const image = (page: Page) => page.locator(".ch-orbit").evaluate((e) => getComputedStyle(e).backgroundImage);

test("執行中的圖示：深色、淺色與減少動態各用自己的圖", async ({ page, request }) => {
  await request.get("/__e2e/long?n=1");
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  await page.goto(`/#/chats/${CHAT}`);
  await expect(page.locator(".ch-run")).toHaveText("執行中");
  // 裝飾用：螢幕閱讀器只讀文字
  await expect(page.locator(".ch-orbit")).toHaveAttribute("aria-hidden", "true");
  for (const colorScheme of ["light", "dark"] as const) {
    for (const reducedMotion of ["no-preference", "reduce"] as const) {
      await page.emulateMedia({ colorScheme, reducedMotion });
      const name = `orbit-${colorScheme}${reducedMotion === "reduce" ? "-still" : ""}`;
      await expect.poll(() => image(page)).toMatch(new RegExp(`/assets/${name}-[\\w-]{8}\\.webp`));
      const url = (await image(page)).slice(5, -2);
      // 真的載入並解碼 (CSP 沒有擋)
      expect(await page.evaluate(async (src) => {
        const i = new Image();
        i.src = src;
        await i.decode();
        return i.naturalWidth;
      }, url)).toBe(60);
    }
  }
  // 指定的主題優先於系統
  await page.emulateMedia({ colorScheme: "dark", reducedMotion: "no-preference" });
  await page.evaluate(() => document.documentElement.setAttribute("data-theme", "light"));
  expect(await image(page)).toContain("/assets/orbit-light-");
});
