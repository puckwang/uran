// 環境頁的「SSH 登入」：填主機 → 核對指紋 → 把公鑰加到主機；修改、移除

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

test("修改 SSH 主機：指紋相同直接儲存、不同要核對、換 key", async ({ page, request }) => {
  await request.get("/__e2e/reset");
  const done = await guard(page);
  await login(page);
  await page.goto("/#/environments/default?section=ssh");
  const sec = page.getByRole("region", { name: "SSH 登入" });
  await sec.getByRole("button", { name: "加入主機" }).click();
  const add = page.getByRole("dialog", { name: "加入 SSH 主機" });
  await add.getByLabel("登入帳號").fill("deploy");
  await add.getByLabel("主機", { exact: true }).fill("192.168.1.20");
  await add.getByLabel("名稱", { exact: true }).fill("prod");
  await add.getByRole("button", { name: "下一步" }).click();
  await add.getByRole("button", { name: "指紋相同，加入" }).click();
  await add.getByRole("button", { name: "完成" }).click();

  const open = async (name: string) => {
    await sec.getByRole("button", { name: `修改 ${name}` }).click();
    return page.getByRole("dialog", { name: `修改 ${name}` });
  };
  const edits = async () => (await (await request.get("/__e2e/ssh-edits")).json()) as Record<string, unknown>[];

  // 沒有修改：關閉，不送出
  let dlg = await open("prod");
  await expect(dlg.getByLabel("主機", { exact: true })).toHaveValue("192.168.1.20");
  await dlg.getByRole("button", { name: "儲存" }).click();
  await expect(dlg).toBeHidden();
  expect(await edits()).toEqual([]);

  // 換 IP、指紋相同：直接儲存，不必動主機
  dlg = await open("prod");
  await dlg.getByLabel("主機", { exact: true }).fill("192.168.1.35");
  await expect(dlg).toContainText("中斷幾秒");
  await dlg.getByRole("button", { name: "下一步" }).click();
  await expect(dlg).toBeHidden();
  await expect(page.getByText("已儲存 prod")).toBeVisible();
  await expect(sec).toContainText("deploy@192.168.1.35:22");

  // 指紋不同、改名
  dlg = await open("prod");
  await dlg.getByLabel("主機", { exact: true }).fill("moved.example.com:2222");
  await dlg.getByLabel("名稱", { exact: true }).fill("web");
  await dlg.getByRole("button", { name: "下一步" }).click();
  await expect(dlg.getByRole("heading", { name: "核對主機指紋" })).toBeFocused();
  await expect(dlg).toContainText("SHA256:Vd2Lk8sPz0QeR5uWm1TnYb7HxGc4JfAo9iKq6CtNw3E");
  await expect(dlg).toContainText("SHA256:q7Yw0m3R2vN8xKcT5bLhZ1dPfUeJ9sGaXoVi4tMn6Ek");
  expect(await edits()).toHaveLength(1);
  await dlg.getByRole("button", { name: "指紋相同，儲存" }).click();
  await expect(dlg.getByRole("heading", { name: "已儲存" })).toBeFocused();
  await expect(dlg.getByLabel("公鑰", { exact: true })).toHaveText(/uran-web$/);
  await dlg.getByRole("button", { name: "完成" }).click();
  await expect(sec).toContainText("deploy@moved.example.com:2222");

  // 貼上私鑰：不完整的不送出；core 拒絕時留在原處
  dlg = await open("web");
  await dlg.getByRole("radio", { name: "貼上私鑰" }).check();
  await dlg.getByRole("button", { name: "儲存" }).click();
  await expect(dlg.getByLabel("私鑰", { exact: true })).toBeFocused();
  await expect(dlg.getByRole("alert")).toContainText("請貼上私鑰");
  const file = (body: string) => `-----BEGIN OPENSSH PRIVATE KEY-----\n${body}\n-----END OPENSSH PRIVATE KEY-----\n`;
  await dlg.getByLabel("私鑰", { exact: true }).fill(file("bG9ja2Vk"));
  await dlg.getByRole("button", { name: "儲存" }).click();
  await expect(dlg.getByRole("alert")).toContainText("有密語");
  await dlg.getByLabel("私鑰", { exact: true }).fill(file("b3BlbnNzaA=="));
  await dlg.getByRole("button", { name: "儲存" }).click();
  await expect(dlg.getByRole("heading", { name: "已儲存" })).toBeFocused();
  await expect(page.locator("body")).not.toContainText("b3BlbnNzaA==");
  await dlg.getByRole("button", { name: "完成" }).click();
  await expect(sec).toContainText("SHA256:gNSIRW+2Iyiuvsdp");
  expect((await edits()).at(-1)).toEqual({ name: "web", new_name: "web", login: null, new_key: { paste: file("b3BlbnNzaA==") } });

  // 抓指紋時取消：不送出
  const before = (await edits()).length;
  dlg = await open("web");
  await dlg.getByLabel("主機", { exact: true }).fill("slow.example.com");
  const scanned = page.waitForResponse("**/ssh/scan");
  await dlg.getByRole("button", { name: "下一步" }).click();
  await dlg.getByRole("button", { name: "取消" }).click();
  await scanned;
  await page.waitForTimeout(200);
  expect(await edits()).toHaveLength(before);

  // 已儲存但沒有套用：說明怎麼做，不留在舊的表單
  dlg = await open("web");
  await dlg.getByLabel("名稱", { exact: true }).fill("stuck");
  await dlg.getByRole("button", { name: "儲存" }).click();
  await expect(dlg).toContainText("uran start");
  await dlg.getByRole("button", { name: "完成" }).click();
  await expect(sec.getByRole("button", { name: "修改 stuck" })).toBeVisible();

  // 三個按鈕在窄的視窗都看得到
  await page.setViewportSize({ width: 390, height: 780 });
  expect(await sec.locator(".tablewrap").evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
  // 圓鈕不佔滿寬度 (否則選項的文字被擠出畫面)
  dlg = await open("stuck");
  expect((await dlg.getByRole("radio", { name: "貼上私鑰" }).boundingBox())?.width).toBeLessThan(30);
  await done();
});
