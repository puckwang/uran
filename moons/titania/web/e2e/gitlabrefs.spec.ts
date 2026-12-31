// 文字中的 GitLab 參照成為連結 (docs/web/components.md「GitLab 參照」)

import { expect, test, type Page } from "@playwright/test";

const MR = "https://gitlab.example.com/group/app/-/merge_requests/12";

async function login(page: Page, at: string) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  await page.goto(at);
}

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("對話：你寫的參照緊接中文也能點；一開始讀不到設定時，讀到後自己變成連結", async ({ page }) => {
  let fail = true;
  await page.route("**/api/settings/config", (r) => (fail ? r.fulfill({ status: 503, json: { error: "busy" } }) : r.continue()));
  await login(page, "/#/chats/new");
  const box = page.getByRole("region", { name: "新對話" }).getByRole("textbox");
  await box.fill("看group/app!12的修改");
  await box.press("Enter");
  const said = page.locator(".ch-i-user");
  await expect(said).toContainText("看group/app!12的修改");
  await expect(said.getByRole("link")).toHaveCount(0);
  fail = false;
  const link = said.getByRole("link", { name: "group/app!12", exact: true });
  await expect(link).toHaveAttribute("href", MR, { timeout: 15_000 });
  await expect(link).toHaveAttribute("target", "_blank");
  await expect(link).toHaveAttribute("rel", "noopener noreferrer");
});

test("任務：內容裡的參照可以點，點了不影響面板", async ({ page, context }) => {
  await context.route("https://gitlab.example.com/**", (r) => r.fulfill({ body: "ok" }));
  await login(page, "/#/tasks");
  await page.getByRole("toolbar", { name: "操作" }).getByRole("button", { name: "新增", exact: true }).click();
  const dlg = page.getByRole("dialog");
  await dlg.getByLabel("標題").fill("接著 group/app!12：補測試");
  await dlg.getByLabel("內容").fill("依「group/app!12」的留言修改");
  await dlg.getByRole("button", { name: "新增", exact: true }).click();
  await page.getByRole("link", { name: "接著 group/app!12：補測試" }).click();
  const blade = page.getByRole("complementary", { name: "詳細" });
  await expect(blade.getByRole("link", { name: "group/app!12", exact: true })).toHaveCount(2);
  const tab = context.waitForEvent("page");
  await blade.locator("pre").getByRole("link", { name: "group/app!12" }).click();
  expect((await tab).url()).toBe(MR);
  await expect(blade).toBeVisible();
});
