// 環境頁的「SSH 登入」：填主機 → 核對指紋 → 把公鑰加到主機；移除

import { expect, test, type Page } from "@playwright/test";
import { track } from "./settle";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

/** CSP 違規 (style 屬性、inline script) 與頁面錯誤 */
async function guard(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if (m.type() === "error" && !/status of 40[019]/.test(m.text())) errors.push(m.text());
  });
  await page.addInitScript(() => {
    document.addEventListener("securitypolicyviolation", (e) => {
      (window as unknown as { __v: string[] }).__v = [...((window as unknown as { __v?: string[] }).__v ?? []), e.effectiveDirective];
    });
  });
  return async () => {
    expect(await page.evaluate(() => (window as unknown as { __v?: string[] }).__v ?? [])).toEqual([]);
    expect(errors).toEqual([]);
  };
}

test.beforeEach(({ page }) => track(page));

test.afterAll(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("加入 SSH 主機、看公鑰、移除", async ({ page, context }) => {
  await context.grantPermissions(["clipboard-write"]);
  const done = await guard(page);
  await login(page);
  await page.goto("/#/environments/default?section=ssh");
  const sec = page.getByRole("region", { name: "SSH 登入" });
  await expect(sec).toContainText("沒有主機");
  await sec.getByRole("button", { name: "加入主機" }).click();
  const dlg = page.getByRole("dialog", { name: "加入 SSH 主機" });
  await expect(dlg.getByLabel("登入帳號")).toBeFocused();

  // 空白送出：每欄的錯誤，焦點到第一個有問題的欄位，不連線
  await dlg.getByLabel("主機", { exact: true }).focus();
  await dlg.getByRole("button", { name: "下一步" }).click();
  await expect(dlg.getByRole("alert")).toHaveCount(3);
  await expect(dlg.getByLabel("登入帳號")).toBeFocused();

  await dlg.getByLabel("登入帳號").fill("deploy");
  // 逐字輸入：port 打到一半時不拆
  await dlg.getByLabel("主機", { exact: true }).pressSequentially("down.example.com:2222");
  await expect(dlg.getByLabel("主機", { exact: true })).toHaveValue("down.example.com:2222");
  await dlg.getByLabel("主機", { exact: true }).blur();
  await expect(dlg.getByLabel("主機", { exact: true })).toHaveValue("down.example.com");
  await expect(dlg.getByLabel("port")).toHaveValue("2222");
  await dlg.getByLabel("名稱", { exact: true }).fill("prod");
  await dlg.getByRole("button", { name: "下一步" }).click();
  await expect(dlg.getByRole("alert")).toContainText("抓不到這台主機的 SSH 指紋");

  await dlg.getByLabel("主機", { exact: true }).fill("gitlab.example.com:22");
  await dlg.getByRole("button", { name: "下一步" }).click();
  await expect(dlg.getByRole("heading", { name: "2/3 核對主機指紋" })).toBeFocused();
  await expect(dlg).toContainText("不經過 uran 的秘密掃描與核准");
  // 第一把 key：ssh 指令的預設對所有環境改變
  await expect(dlg).toContainText("所有環境的 Agent 都可以執行 ssh");
  await dlg.getByRole("button", { name: "上一步" }).click();
  await expect(dlg.getByLabel("登入帳號")).toHaveValue("deploy");
  await dlg.getByLabel("主機", { exact: true }).fill("prod.example.com");
  await dlg.getByRole("button", { name: "下一步" }).click();
  await expect(dlg).toContainText("SHA256:q7Yw0m3R2vN8xKcT5bLhZ1dPfUeJ9sGaXoVi4tMn6Ek");
  await expect(dlg).toContainText("deploy@prod.example.com:22");
  await expect(dlg).not.toContainText("GitLab");
  // 核對前還沒有加入
  await expect(sec.getByRole("row")).toHaveCount(0);

  await dlg.getByRole("button", { name: "指紋相同，加入" }).click();
  await expect(dlg.getByRole("heading", { name: "3/3 把公鑰加到主機" })).toBeFocused();
  await expect(dlg).toContainText("uran start");
  await dlg.getByRole("button", { name: "複製公鑰" }).click();
  await expect(dlg.getByRole("button", { name: "複製公鑰" })).toHaveAttribute("title", "已複製");
  await expect(dlg.getByLabel("公鑰", { exact: true })).toHaveText(/^restrict,pty ssh-ed25519 \S+ uran-prod$/);
  await dlg.getByRole("button", { name: "完成" }).click();
  await expect(dlg).toBeHidden();
  await expect(sec.getByRole("row").filter({ hasText: "prod" })).toContainText("deploy@prod.example.com:22");

  // 窄的視窗：指紋換行，「移除」不被裁掉
  await page.setViewportSize({ width: 1100, height: 760 });
  await sec.getByRole("button", { name: "移除 prod" }).scrollIntoViewIfNeeded();
  expect(await sec.locator(".tablewrap").evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
  await sec.getByRole("button", { name: "prod 的公鑰" }).click();
  const key = page.getByRole("dialog", { name: "prod 的公鑰" });
  await expect(key).toContainText("restrict,pty ssh-ed25519");
  await key.locator(".dialog-f").getByRole("button", { name: "關閉" }).click();

  await sec.getByRole("button", { name: "移除 prod" }).click();
  const ask = page.getByRole("dialog", { name: "移除 SSH 登入" });
  await expect(ask).toContainText("authorized_keys");
  await ask.getByRole("button", { name: "移除" }).click();
  await expect(sec).toContainText("沒有主機");
  await done();
});
