// 對話中的檔案路徑：縮寫、滑過看完整的路徑、在右側檢視、以本機的 App 開 (docs/web/chats.md「檔案」)

import { expect, test, type Page } from "@playwright/test";
import { track } from "./settle";

declare const Buffer: { from(s: string): never };

async function open(page: Page, host = "", more = "") {
  track(page);
  // 頁面的 Permissions-Policy 不允許讀剪貼簿：記下寫入的內容
  await page.addInitScript(() => {
    navigator.clipboard.writeText = (t: string) => {
      document.documentElement.dataset.copied = t;
      return Promise.resolve();
    };
  });
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
  const { id } = (await (await page.request.get(`/__e2e/files?more=${encodeURIComponent(more)}`)).json()) as { id: string };
  await page.goto(`/#/${host}chats/${id}`);
  await expect(page.getByText("報告寫好了")).toBeVisible();
}

const chip = (page: Page, path: string) => page.getByRole("log", { name: "訊息" }).getByRole("button", { name: `開啟 ${path}`, exact: true });
const viewer = (page: Page) => page.getByRole("region", { name: "檔案", exact: true });

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("檔案：路徑顯示縮寫，滑過看得到電腦上的路徑並複製", async ({ page }) => {
  const errors: string[] = [];
  page.on("console", (m) => m.type() === "error" && errors.push(m.text()));
  await open(page);
  await expect(chip(page, "src/auth/login.ts")).toHaveText("login.ts:39");
  await expect(chip(page, "api/README.md")).toHaveText("api/README.md");
  await expect(page.locator(".fp-open").filter({ hasText: "逾時的處理" })).toHaveCount(1);
  // 使用者的訊息也是
  await expect(page.locator(".ch-bubble .fp-open")).toHaveText("session.ts:10");
  await expect(page.getByRole("log").getByRole("button", { name: "npm test" })).toHaveCount(0);

  await chip(page, "src/auth/login.ts").hover();
  const tip = page.locator(".fp-tip");
  await expect(tip).toContainText("/Users/me/uran-workspace/main/src/auth/login.ts");
  await tip.getByRole("button", { name: "複製" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-copied", "/Users/me/uran-workspace/main/src/auth/login.ts");
  await page.mouse.move(5, 5);
  await expect(tip).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("檔案：在右側檢視，標示指定的行，Markdown 有預覽", async ({ page }) => {
  const errors: string[] = [];
  page.on("console", (m) => m.type() === "error" && errors.push(m.text()));
  await open(page);
  await chip(page, "src/auth/login.ts").click();
  const v = viewer(page);
  await expect(v.getByRole("heading", { name: /login\.ts$/ })).toBeFocused();
  await expect(v).toContainText("54 行");
  await expect(v.locator(".fv-src .hl-k").first()).toHaveText("import");
  // 指定的行在畫面中，標示與文字對齊
  const mark = v.locator(".fv-mark");
  await expect(mark).toBeInViewport();
  const line = await v.locator(".fv-src").evaluate((el) => {
    const w = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
    for (let n = w.nextNode(); n; n = w.nextNode()) {
      const at = n.textContent!.indexOf("createSession");
      if (at < 0 || n.parentElement!.className !== "hl-f") continue;
      const r = document.createRange();
      r.selectNode(n);
      return r.getBoundingClientRect().top;
    }
    return -1;
  });
  const box = (await mark.boundingBox())!;
  expect(line).toBeGreaterThanOrEqual(box.y - 1);
  expect(line).toBeLessThan(box.y + box.height);
  // 對話還看得到，寬度可以調整
  await expect(page.getByLabel("下一句")).toBeVisible();
  const split = page.getByRole("separator", { name: "側欄的寬度" });
  const before = (await v.boundingBox())!.width;
  await split.press("ArrowRight");
  await expect.poll(async () => (await v.boundingBox())!.width).toBeLessThan(before);
  await v.getByRole("button", { name: "放大" }).click();
  await expect(v.getByRole("button", { name: "縮小" })).toBeVisible();
  await expect(page.locator("#ch-side")).toHaveClass(/cover/);
  await v.getByRole("button", { name: "縮小" }).click();

  // 換一個檔案：Markdown 先顯示預覽，HTML 不執行
  await chip(page, "/workspace/main/reports/login.md").click();
  await expect(v.getByRole("heading", { name: "登入流程檢查報告" })).toBeVisible();
  await expect(v.locator("img")).toHaveCount(0);
  await expect(v.locator("pre .hl-k").first()).toHaveText("const");
  await v.getByRole("button", { name: "原始碼" }).click();
  await expect(v.locator(".fv-src")).toContainText("# 登入流程檢查報告");
  await v.getByRole("button", { name: "複製內容" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-copied", /^# 登入流程檢查報告/);
  // 開著的檔案可以切換；Esc 關閉正在看的，都關閉後側欄收起
  const list = page.getByRole("list", { name: "開著的檔案" });
  await expect(list.getByRole("listitem")).toHaveText(["login.ts", "login.md"]);
  await list.getByRole("button", { name: "login.ts", exact: true }).click();
  await expect(v).toContainText("54 行");
  await list.getByRole("button", { name: "login.md", exact: true }).click();
  await list.getByRole("button", { name: "關閉 login.ts" }).click();
  await expect(list).toHaveCount(0);
  await v.getByRole("heading", { name: /login\.md$/ }).press("Escape");
  await expect(v).toHaveCount(0);
  await expect(page.locator("#ch-side")).toHaveCount(0);
  await expect(chip(page, "/workspace/main/reports/login.md")).toBeFocused();
  expect(errors).toEqual([]);
});

test("檔案：以設定的 App 開；圖片與 PDF 直接開，不能看的說明原因", async ({ page }) => {
  await open(page);
  const sent: unknown[] = [];
  page.on("request", (r) => r.url().endsWith("/api/chats/file-open") && sent.push(r.postDataJSON()));
  await chip(page, "src/auth/login.ts").click();
  const v = viewer(page);
  await v.getByRole("button", { name: "用 Zed 開啟" }).click();
  await expect(v.getByRole("status")).toHaveText("已開啟");
  await v.getByRole("button", { name: "其他開啟方式" }).click();
  await v.getByRole("menuitem", { name: "複製電腦上的路徑" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-copied", "/Users/me/uran-workspace/main/src/auth/login.ts");
  await v.getByRole("button", { name: "其他開啟方式" }).click();
  await v.getByRole("menuitem", { name: "在 Finder 顯示" }).click();
  await expect(v.getByRole("status")).toHaveText("已顯示檔案的位置");
  expect(sent).toMatchObject([
    { path: "/workspace/main/src/auth/login.ts", reveal: false },
    { path: "/workspace/main/src/auth/login.ts", reveal: true },
  ]);
  await v.getByRole("button", { name: "關閉檔案" }).click();

  await chip(page, "docs/spec.pdf").click();
  await expect(page.locator(".fp-tip")).toContainText("已開啟");
  await expect(v).toHaveCount(0);
  await chip(page, "/tmp/login.png").click();
  await expect(page.locator(".fp-tip").filter({ hasText: "已開啟唯讀副本" })).toContainText("/tmp/login.png");

  await chip(page, "config/app.conf").click();
  await expect(v).toContainText("這個檔案可能含有機密");
  await expect(v.getByRole("button", { name: /開啟$/ })).toHaveCount(0);
  await v.getByRole("button", { name: "關閉檔案" }).click();

  // 改用別的 App
  await chip(page, "src/auth/login.ts").click();
  await v.getByRole("button", { name: "其他開啟方式" }).click();
  await v.getByRole("menuitem", { name: "更改開啟的 App" }).click();
  await expect(page.getByText("文字檔用哪個 App 開")).toBeVisible();
});

test("檔案：同一個檔案的另一行；容器停著時開的是原檔；瀏覽器畫面留在自己的分頁", async ({ page }) => {
  await open(page, "", "`docs/a.md`、`docs/a.md:3` 與 `src/stopped.ts`");
  const v = viewer(page);
  await chip(page, "docs/a.md").first().click();
  await expect(v.getByRole("heading", { name: "登入流程檢查報告" })).toBeVisible();
  await chip(page, "docs/a.md").last().click();
  await expect(v.locator(".fv-mark")).toBeInViewport();
  await v.getByRole("button", { name: "關閉檔案" }).click();

  await page.getByRole("button", { name: "對話操作" }).click();
  await page.getByRole("menuitemcheckbox", { name: "瀏覽器畫面" }).click();
  const browser = page.getByRole("region", { name: "瀏覽器畫面" });
  await expect(browser).toBeVisible();
  await chip(page, "src/stopped.ts").click();
  await expect(v).toContainText("Agent 的容器沒有在執行");
  await expect(browser).toBeHidden();
  await expect(v).not.toContainText("副本");
  await v.getByRole("button", { name: "用電腦上的 App 開啟" }).click();
  await expect(v.getByRole("status")).toHaveText("已開啟");
  await page.getByRole("tab", { name: /^瀏覽器/ }).click();
  await expect(browser).toBeVisible();
});

test("檔案：送出的 Mac 路徑換成 Agent 看得到的，訊息只有一則", async ({ page }) => {
  await open(page);
  const box = page.getByRole("textbox", { name: "下一句" });
  await box.fill("看一下 /Users/me/uran-workspace/main/src/a.ts:10 的逾時");
  await box.press("Enter");
  await expect(chip(page, "/workspace/main/src/a.ts")).toBeVisible();
  await expect(page.locator(".ch-bubble").filter({ hasText: "看一下" })).toHaveCount(1);
});

test("檔案：其他主機的開唯讀副本；貼上這台 Mac 的路徑會提醒", async ({ page, request }) => {
  await request.get("/__e2e/hosts?set=vm");
  await open(page, "h/vm/");
  await chip(page, "src/auth/login.ts").click();
  const v = viewer(page);
  // 讀取中也是 status：指明是說明的那一個
  await expect(v.locator(".fv-note")).toContainText("這個檔案在主機 vm 上");
  await v.getByRole("button", { name: "用 Zed 開啟副本" }).click();
  await expect(v.getByRole("status")).toContainText("已開啟唯讀副本");
  const box = page.getByLabel("下一句");
  await box.fill("看一下 /Users/me/uran-workspace/main/session.ts:10 的逾時");
  const far = page.locator(".cmp-far");
  await expect(far).toContainText("session.ts 在這台 Mac，主機 vm 的 Agent 讀不到");
  const picked = page.waitForEvent("filechooser");
  await far.getByRole("button", { name: "改成附加檔案" }).click();
  await (await picked).setFiles({ name: "session.ts", mimeType: "text/plain", buffer: Buffer.from("x") });
  await expect(far).toHaveCount(0);
  await expect(box).toHaveValue("看一下 session.ts 的逾時");
  await expect(page.getByRole("list", { name: "要附加的檔案" })).toContainText("session.ts");
});

test.describe("手機", () => {
  test.use({ viewport: { width: 390, height: 800 }, hasTouch: true, isMobile: true });
  test("檔案：蓋滿對話，沒有電腦上的 App", async ({ page }) => {
    await open(page);
    await chip(page, "src/auth/login.ts").tap();
    const v = viewer(page);
    await expect(v.locator(".fv-mark")).toBeInViewport();
    expect((await v.boundingBox())!.width).toBe(390);
    await expect(v.getByRole("button", { name: /Zed/ })).toHaveCount(0);
    // Esc 與「回到對話」相同：檔案留在側欄
    await v.getByRole("heading", { level: 2 }).press("Escape");
    await expect(v).toHaveCount(0);
    await page.getByRole("button", { name: /^打開側欄.*檔案/ }).tap();
    await expect(v).toContainText("54 行");
    await page.getByRole("button", { name: "回到對話" }).tap();
    await expect(v).toHaveCount(0);
    await chip(page, "docs/spec.pdf").tap();
    await expect(v).toContainText("這種檔案不能在這裡看");
    await v.getByRole("button", { name: "複製路徑" }).tap();
    await expect(page.locator("html")).toHaveAttribute("data-copied", "/Users/me/uran-workspace/main/docs/spec.pdf");
  });
});
