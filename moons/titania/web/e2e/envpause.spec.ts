// 環境頁：Agent 的 Secret、機密檔案、SSH 登入一起暫停與恢復；設定跟著別台、其他主機時不能改

import { expect, test } from "@playwright/test";
import { track } from "./settle";

test.beforeEach(({ page }) => track(page));

test.afterAll(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("Secret、機密檔案、SSH 登入：勾選後一起暫停、恢復", async ({ page, request }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  const post = async (path: string, body: unknown) => expect(await page.evaluate(([p, b]) => fetch(p as string, { method: "POST", headers: { "Content-Type": "application/json", "X-Uran-CSRF": localStorage.getItem("uran.csrf")! }, body: JSON.stringify(b) }).then((r) => r.status), [path, body] as const)).toBe(200);
  const at = { environment: "default" };
  for (const name of ["A_TOKEN", "B_TOKEN"]) await post("/api/environments/secrets/set", { ...at, name, about: "", value: "abcd1234efgh", create: true });
  for (const name of ["a.env", "b.env"]) await post("/api/environments/secret-files/set", { ...at, name, about: "", data: "QT0x", mask: [], plain: [], create: true });
  for (const name of ["prod", "stage"]) await post("/api/environments/ssh/add", { ...at, name, user: "deploy", host: `${name}.example.com:22`, host_key: "x" });
  const sent = async () => (await (await request.get("/__e2e/pauses")).json()) as unknown[];

  const cases = [
    { section: "secrets", region: "Agent 的 Secret", unit: "Secret", count: "2 個 Secret", names: ["A_TOKEN", "B_TOKEN"], says: ["下一個回合起，Agent 拿不到", "已啟動的程式仍保有它"], body: at },
    { section: "secrets", shot: "files", region: "機密檔案", unit: "機密檔案", count: "2 個機密檔案", names: ["a.env", "b.env"], says: ["Agent 立即讀不到", "已讀過它的程式仍保有內容"], body: at },
    { section: "ssh", region: "SSH 登入", unit: "SSH 登入", count: "2 個 SSH 登入", names: ["prod", "stage"], says: ["已登入的會斷線", "所有 Agent 的網路會中斷幾秒"], body: {} },
  ];
  for (const c of cases) {
    await page.goto(`/#/environments/default?section=${c.section}`);
    const sec = page.getByRole("region", { name: c.region, exact: true });
    const row = (n: string) => sec.getByRole("row").filter({ hasText: n });
    const before = (await sent()).length;
    // 選了才出現
    await expect(sec.getByRole("button", { name: "暫停", exact: true })).toHaveCount(0);
    await sec.getByRole("checkbox", { name: "全選" }).check();
    await expect(sec.getByRole("button", { name: "恢復", exact: true })).toBeDisabled();
    await sec.getByRole("button", { name: "暫停", exact: true }).click();
    const dlg = page.getByRole("dialog", { name: new RegExp(`^暫停 ?${c.unit}$`) });
    await expect(dlg).toContainText(`暫停 ${c.count}？`);
    for (const t of c.says) await expect(dlg).toContainText(t);
    await dlg.getByRole("button", { name: "暫停" }).click();
    for (const n of c.names) await expect(row(n)).toContainText("已暫停");
    await expect(sec.getByRole("button", { name: "暫停", exact: true })).toHaveCount(0);
    await page.screenshot({ path: `test-results/envpause-${c.shot ?? c.section}.png` });

    await sec.getByRole("button", { name: /^恢復 / }).first().click();
    const back = page.getByRole("dialog", { name: new RegExp(`^恢復 ?${c.unit}$`) });
    await expect(back).toContainText(c.names[0]!);
    await back.getByRole("button", { name: "恢復" }).click();
    await expect(row(c.names[0]!)).toContainText("使用中");
    await expect(row(c.names[1]!)).toContainText("已暫停");
    expect((await sent()).slice(before)).toEqual([
      { ...c.body, names: c.names, paused: true },
      { ...c.body, names: [c.names[0]], paused: false },
    ]);
  }
  // 窄螢幕：卡片列不超出畫面
  await page.setViewportSize({ width: 390, height: 844 });
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  expect(errors).toEqual([]);
});
