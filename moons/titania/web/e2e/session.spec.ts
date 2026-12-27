// session 到期、重新登入、登出與 render 例外 (docs/web/README.md「登入」、docs/web/components.md「未儲存的修改」)

import { expect, test, type Locator, type Page } from "@playwright/test";

const TOKEN = "glpat-e2e-very-secret-value";

async function signIn(page: Page) {
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
}

async function login(page: Page) {
  await page.goto("/");
  await signIn(page);
  await expect(page.locator("#main")).toBeVisible();
}

const advance = (page: Page) => page.request.get(`/__e2e/advance?ms=${31 * 60_000}`);

/** 到期後操作：背景的讀取可能先發現到期而已經換成登入畫面，這時按鈕不在，由之後的檢查確認 */
const clickExpired = (target: Locator) => target.click({ timeout: 2_000 }).catch(() => undefined);

/** DOM 內 (屬性、輸入框的值) 與瀏覽器儲存空間有沒有這段文字 */
const leaks = (page: Page, text: string) =>
  page.evaluate(
    (t) =>
      document.documentElement.outerHTML.includes(t) ||
      [...document.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("input, textarea")].some((x) => x.value.includes(t) || x.defaultValue.includes(t)) ||
      JSON.stringify({ ...localStorage, ...sessionStorage }).includes(t),
    text,
  );

/** React 的 state (含上一次 render 的) 有沒有這段文字 */
const inState = (page: Page, text: string) =>
  page.evaluate((t) => {
    const root = document.getElementById("root") as unknown as Record<string, unknown>;
    const key = Object.keys(root).find((k) => k.startsWith("__reactContainer$"))!;
    const seen = new Set<unknown>();
    const walk = (f: Record<string, unknown> | null): boolean => {
      for (; f; f = f.sibling as Record<string, unknown> | null) {
        if (seen.has(f)) return false;
        seen.add(f);
        for (let h = f.memoizedState as { memoizedState?: unknown; next?: unknown } | null; h && typeof h === "object" && "next" in h; h = h.next as typeof h) {
          try {
            if ((JSON.stringify(h.memoizedState) ?? "").includes(t)) return true;
          } catch {
            // 含 DOM 或循環參考的 hook
          }
        }
        if (walk(f.child as Record<string, unknown> | null)) return true;
      }
      return false;
    };
    return walk(root[key] as Record<string, unknown>);
  }, text);

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("Secret：session 到期時立即從 DOM 與 state 清掉，不留在隱藏的頁面", async ({ page }) => {
  await login(page);
  await page.goto("/#/settings/secrets");
  await page.locator("[name=gitlab-bot-token]").fill(TOKEN);
  expect(await inState(page, TOKEN)).toBe(true);
  await advance(page);
  await clickExpired(page.getByRole("button", { name: "儲存", exact: true }));
  await expect(page.getByLabel("密碼")).toBeVisible();
  expect(await leaks(page, TOKEN)).toBe(false);
  expect(await inState(page, TOKEN)).toBe(false);
  await expect(page.getByText("輸入中的 Secret 與憑證已清除")).toBeVisible();
  await signIn(page);
  await page.goto("/#/settings/secrets");
  await expect(page.locator("[name=gitlab-bot-token]")).toHaveValue("");
});

test("Secret：焦點還在輸入框時由背景的讀取發現到期，也不留在 state", async ({ page }) => {
  await login(page);
  await page.goto("/#/settings/secrets");
  await page.locator("[name=gitlab-bot-token]").fill(TOKEN);
  await advance(page);
  await expect(page.getByLabel("密碼")).toBeVisible();
  expect(await leaks(page, TOKEN)).toBe(false);
  expect(await inState(page, TOKEN)).toBe(false);
});

test("私有 registry 的憑證：session 到期時立即清掉", async ({ page }) => {
  await login(page);
  await page.goto("/#/settings/registries");
  await page.getByRole("button", { name: "新增", exact: true }).click();
  await page.locator("[name=name]").fill("nexus");
  await page.getByRole("dialog").getByRole("combobox", { name: "認證" }).click();
  await page.getByRole("option", { name: "Bearer" }).click();
  await page.locator("[name=credential]").fill(TOKEN);
  await advance(page);
  await page.locator("[name=url]").fill("https://nexus.example.internal/repository/npm/");
  await page.getByRole("dialog").getByRole("button", { name: "新增", exact: true }).click();
  await page.getByRole("dialog", { name: "確認新增 registry" }).getByRole("button", { name: "確認新增" }).click();
  await expect(page.getByLabel("密碼")).toBeVisible();
  expect(await leaks(page, TOKEN)).toBe(false);
});

test("重新登入後焦點回到原本的欄位，另一個分頁登入也會恢復", async ({ page, context }) => {
  await login(page);
  await page.goto("/#/environments/web?section=claude");
  const area = page.locator("[name=env-memory]");
  await area.fill("# 草稿");
  await advance(page);
  await area.press("End");
  // 焦點留在欄位時由背景的讀取發現到期
  await page.evaluate(() => (document.querySelector('.cmdbar button:last-of-type') as HTMLElement).click());
  const again = page.getByRole("dialog", { name: "重新登入" });
  await expect(again).toBeVisible();
  const second = await context.newPage();
  await second.goto("/");
  await signIn(second);
  await expect(second.locator("#main")).toBeVisible();
  await expect(again).toHaveCount(0);
  await expect(area).toHaveValue("# 草稿");
  await expect(area).toBeFocused();
  // 到期時失敗的讀取已重讀
  await expect(page.locator("#toasts").getByRole("alert")).toHaveCount(0);
});

test("另一個分頁以別的帳號登入：停在登入框，草稿不動", async ({ page, context }) => {
  await login(page);
  await page.goto("/#/environments/web?section=claude");
  await page.locator("[name=env-memory]").fill("# 草稿");
  await advance(page);
  // 由讀取發現到期；背景的串流可能先發現而把頁面藏起來，所以不等按鈕可以點
  await page.evaluate(() => (document.querySelector(".cmdbar button:last-of-type") as HTMLElement).click());
  const again = page.getByRole("dialog", { name: "重新登入" });
  await expect(again).toBeVisible();
  await page.route("**/api/session", (r) => r.fulfill({ json: { user: "other" } }));
  const second = await context.newPage();
  await second.goto("/");
  const asked = page.waitForResponse("**/api/session");
  await signIn(second);
  await asked;
  await page.waitForTimeout(300);
  await expect(again).toBeVisible();
  await expect(page.locator("[name=env-memory]")).toHaveValue("# 草稿");
});

test("有未儲存的修改時登出先確認", async ({ page }) => {
  await login(page);
  await page.goto("/#/environments/web?section=claude");
  const area = page.locator("[name=env-memory]");
  await area.fill("# 草稿");
  const out = async () => {
    await page.getByRole("button", { name: "使用者選單" }).click();
    await page.getByRole("menuitem", { name: "登出" }).click();
  };
  await out();
  const ask = page.getByRole("dialog", { name: "登出" });
  await ask.getByRole("button", { name: "取消" }).click();
  await expect(area).toHaveValue("# 草稿");
  await out();
  await ask.getByRole("button", { name: "放棄變更並登出" }).click();
  await expect(page.getByLabel("密碼")).toBeVisible();
});

test("render 例外：只有內容區顯示錯誤，換頁後恢復", async ({ page }) => {
  await login(page);
  await page.route("**/api/usage?*", (r) => r.fulfill({ json: { sessions: [{}] } }));
  await page.goto("/#/usage");
  await expect(page.getByText("畫面發生錯誤")).toBeVisible();
  await expect(page.getByRole("button", { name: "重新整理" })).toBeVisible();
  await expect(page.getByRole("button", { name: "使用者選單" })).toBeVisible();
  await page.goto("/#/tasks");
  await expect(page.getByRole("heading", { name: "任務", exact: true })).toBeVisible();
  await expect(page.getByText("畫面發生錯誤")).toHaveCount(0);
});
