// 對話「⋯ → 對話用量」的 E2E (docs/web/chats.md「對話用量」)

import { expect, test, type APIRequestContext, type Page } from "@playwright/test";
import { track } from "./settle";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

const main = async (request: APIRequestContext): Promise<string> => (await (await request.get("/__e2e/coordinator")).json()).main;
/** 主對話開的 Thread、遠端對話 (假伺服器的 REMOTE_CHAT) */
const THREAD = "00000000-0000-4000-8000-000000000004";
const REMOTE = "5c1d7a90-3f2e-4b6a-9c8d-0e1f2a3b4c5d";
const dialog = (page: Page) => page.getByRole("dialog", { name: "對話用量" });
const tile = (page: Page, name: string) => dialog(page).locator(".us-tile").filter({ hasText: name }).locator(".us-v");
const open = async (page: Page, within = "#main") => {
  await page.locator(within).getByRole("button", { name: "對話操作" }).last().click();
  await page.getByRole("menuitem", { name: "對話用量" }).click();
};

test.beforeEach(async ({ page, request }) => {
  await request.get("/__e2e/reset");
  track(page);
});

test.use({ actionTimeout: 5000 });

for (const [w, h, scheme] of [[1440, 900, "light"], [1440, 900, "dark"], [390, 844, "light"]] as const) {
  test(`對話用量 (寬 ${w}、${scheme})：總覽、時間軸與診斷，不超出畫面，關閉後焦點回到「⋯」`, async ({ page, request }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width: w, height: h });
    const id = await main(request);
    await login(page);
    await page.goto(`/#/chats/${id}`);
    await open(page);
    // 8.4712 + 4 × 3.315，含 subagent
    await expect(tile(page, "金額")).toHaveText("$21.73");
    await expect(tile(page, "Subagents")).toHaveText("4");
    await expect(dialog(page).getByRole("img", { name: "context 的時間軸" })).toBeVisible();
    await expect(dialog(page).getByText("個 subagent 用 Opus")).toBeVisible();
    await expect(dialog(page).getByText("不含 Thread")).toBeVisible();
    const body = dialog(page).locator(".dialog-b");
    expect(await body.evaluate((e) => e.scrollWidth - e.clientWidth)).toBe(0);
    await page.screenshot({ path: `test-results/chatusage-${w}-${scheme}.png` });
    await page.keyboard.press("Escape");
    await expect(dialog(page)).toHaveCount(0);
    await expect(page.locator("#main").getByRole("button", { name: "對話操作" }).last()).toBeFocused();
  });
}

test("對話用量：還沒有紀錄時說明原因；只查這段對話的 Agent 與 id，打開才讀", async ({ page, request }) => {
  const id = await main(request);
  await login(page);
  const asked: string[] = [];
  page.on("request", (r) => r.url().includes("/api/usage/session") && asked.push(new URL(r.url()).search));
  // 右分割的 Thread 看自己的
  await page.goto(`/#/chats/${id}?side=${THREAD}`);
  const side = page.locator("#ch-side");
  await expect(side.getByRole("button", { name: "對話操作" })).toBeVisible();
  expect(asked).toEqual([]);
  await open(page, "#ch-side");
  await expect(dialog(page)).toContainText("沒有用量紀錄");
  await expect(dialog(page).getByText("不含 Thread")).toHaveCount(0);
  expect(asked).toHaveLength(1);
  expect(asked[0]).toContain(`session=${THREAD}`);
});

test("遠端對話也有對話用量", async ({ page }) => {
  await login(page);
  await page.goto(`/#/agents/main/remote/${REMOTE}`);
  await page.getByRole("button", { name: "對話用量" }).click();
  await expect(tile(page, "金額")).toHaveText("$21.73");
});
