// 從備份還原後暫停的事 (docs/backup.md)：在待辦選繼續或不做。

import { expect, test, type APIRequestContext } from "@playwright/test";
import { track } from "./settle";

const calls = async (request: APIRequestContext) => (await (await request.get("/__e2e/restored?calls")).json()) as { id: number; resume: boolean }[];

test.beforeEach(async ({ page, request }) => {
  await request.get("/__e2e/reset");
  await request.get("/__e2e/restored");
  track(page);
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  await page.goto("/#/approvals");
});
test.use({ actionTimeout: 5000 });
test.afterAll(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("逐件選繼續或不做；做不到的留著並寫出原因", async ({ page, request }) => {
  const card = page.getByRole("region", { name: "還原後暫停" });
  await expect(card).toContainText("還原後暫停 6 件");
  await expect(card).toContainText("<b>登入</b>");
  await expect(card.getByRole("listitem")).toHaveCount(5);
  await card.getByRole("button", { name: "全部 6 件" }).click();
  await expect(card.getByRole("listitem")).toHaveCount(6);

  await card.getByRole("button", { name: /^不做 你排入的訊息/ }).click();
  await expect(card).toContainText("還原後暫停 5 件");
  await card.getByRole("button", { name: /^繼續 流程/ }).click();
  await expect(card).toContainText("還原後暫停 4 件");
  await card.getByRole("button", { name: /^繼續 排程/ }).click();
  await expect(page.getByText("1 件沒有完成").first()).toBeVisible();
  await expect(card).toContainText("還原後暫停 4 件");
  expect(await calls(request)).toEqual([
    { id: 1, resume: false },
    { id: 3, resume: true },
    { id: 2, resume: true },
  ]);
});

test("一次處理全部要先確認", async ({ page, request }) => {
  const card = page.getByRole("region", { name: "還原後暫停" });
  await card.getByRole("button", { name: "全部繼續" }).click();
  const ask = page.getByRole("alertdialog").or(page.getByRole("dialog"));
  await expect(ask).toContainText("已經做過的會重複");
  await ask.getByRole("button", { name: "取消" }).click();
  expect(await calls(request)).toEqual([]);
  await card.getByRole("button", { name: "全部不做" }).click();
  await ask.getByRole("button", { name: "全部不做" }).click();
  await expect(card).toHaveCount(0);
  expect((await calls(request)).map((c) => c.resume)).toEqual(Array(6).fill(false));
});
