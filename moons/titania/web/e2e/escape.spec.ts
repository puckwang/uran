// Esc 一次只關一層：提示、選單、對話框、側邊面板、抽屜 (docs/web/components.md)

import { expect, test, type Page } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

test.afterEach(async ({ request }) => {
  await request.get("/__e2e/reset");
});

test("對話框內的 ⓘ：第一次 Esc 只收提示，第二次才關閉對話框", async ({ page }) => {
  await login(page);
  await page.goto("/#/settings/network");
  await page.getByRole("button", { name: "新增", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "新增網域" });
  const domain = dialog.getByRole("textbox", { name: "網域" });
  await domain.fill("example.org");
  await dialog.getByRole("button", { name: "符合的網域" }).focus();
  await expect(page.locator(".tip-layer")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.locator(".tip-layer")).toBeHidden();
  await expect(domain).toHaveValue("example.org");
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
});

test("鍵盤焦點的提示：滑鼠沒動而版面移到它下面時留著，滑鼠移開才收", async ({ page }) => {
  await login(page);
  await page.goto("/#/settings/network");
  await page.getByRole("button", { name: "新增", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "新增網域" });
  await dialog.getByRole("button", { name: "符合的網域" }).focus();
  const tip = page.locator(".tip-layer");
  await expect(tip).toBeVisible();
  // 對話框蓋滿畫面：瀏覽器對沒有動的滑鼠補送 pointerover
  await dialog.evaluate((d) => {
    d.addEventListener("pointerover", () => d.setAttribute("data-over", ""), { once: true });
    d.style.cssText = "width:100vw;max-width:none;height:100vh;max-height:none";
  });
  await expect(dialog).toHaveAttribute("data-over", "");
  await expect(tip).toBeVisible();
  // 還在同一個元素內，只要滑鼠真的動了就收
  const at = await dialog.evaluate((d) => {
    const r = d.getBoundingClientRect();
    return { x: r.right - 3, y: r.bottom - 3 };
  });
  await page.mouse.move(at.x, at.y);
  await expect(tip).toBeHidden();
});

test("鍵盤焦點的提示：版面把別的提示移到滑鼠下面時，滑鼠一動就換成它", async ({ page }) => {
  await login(page);
  await page.goto("/#/settings/network");
  await page.getByRole("button", { name: "新增", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "新增網域" });
  await page.mouse.move(300, 300);
  await dialog.getByRole("button", { name: "符合的網域" }).focus();
  const tip = page.locator(".tip-layer");
  await expect(tip).toBeVisible();
  await dialog.evaluate((d) => {
    const b = document.createElement("div");
    b.dataset.tip = "另一個提示";
    b.style.cssText = "position:fixed;left:250px;top:250px;width:100px;height:100px;z-index:9";
    b.addEventListener("pointerover", () => d.setAttribute("data-over", ""), { once: true });
    d.append(b);
  });
  await expect(dialog).toHaveAttribute("data-over", "");
  await expect(tip).not.toHaveText("另一個提示");
  await page.mouse.move(304, 304);
  await expect(tip).toHaveText("另一個提示");
});

test("任務面板：回答打到一半按 Esc 不關閉；焦點離開輸入框後 Esc 才關閉", async ({ page }) => {
  await login(page);
  await page.goto("/#/tasks?id=18");
  const blade = page.getByRole("complementary", { name: "詳細" });
  const answer = blade.getByRole("textbox", { name: "回答" });
  await answer.fill("放進 Q1");
  await page.keyboard.press("Escape");
  await expect(answer).toHaveValue("放進 Q1");
  await blade.locator(".blade-h h2").focus();
  await page.keyboard.press("Escape");
  await expect(blade).toHaveCount(0);
});

test("手機的抽屜：Esc 先關閉裡面的選單與對話框，抽屜留著", async ({ page, request }) => {
  await request.get("/__e2e/archived?n=1");
  await page.setViewportSize({ width: 390, height: 800 });
  await login(page);
  await page.getByRole("button", { name: "開啟導覽" }).click();
  const nav = page.getByRole("navigation", { name: "主要" });
  await nav.getByRole("button", { name: "篩選對話" }).click();
  await expect(nav.getByRole("menu")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(nav.getByRole("menu")).toHaveCount(0);
  await expect(nav).toBeVisible();
  await expect(nav.getByRole("button", { name: "篩選對話" })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(nav).toBeHidden();
});
