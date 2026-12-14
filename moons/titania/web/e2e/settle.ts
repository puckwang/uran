// networkidle 的替代：即時更新的串流 (/api/stream) 一直連著，networkidle 永遠等不到。
// 改為等串流以外的請求都結束，且 500 ms 內沒有新的請求。追蹤在每個測試開始時安裝 (track)。

import { expect, type Page, type Request } from "@playwright/test";

interface Tracker {
  pending: Set<Request>;
  last: number;
}

const trackers = new WeakMap<Page, Tracker>();

function isStream(r: Request): boolean {
  return new URL(r.url()).pathname === "/api/stream";
}

export function track(page: Page): void {
  const t: Tracker = { pending: new Set(), last: Date.now() };
  trackers.set(page, t);
  page.on("request", (r) => {
    if (isStream(r)) return;
    t.pending.add(r);
    t.last = Date.now();
  });
  const done = (r: Request) => {
    if (t.pending.delete(r)) t.last = Date.now();
  };
  page.on("requestfinished", done);
  page.on("requestfailed", done);
}

export async function settle(page: Page): Promise<void> {
  const t = trackers.get(page);
  if (!t) throw new Error("track(page) was not called");
  await expect.poll(() => t.pending.size === 0 && Date.now() - t.last >= 500, { timeout: 15_000, intervals: [100] }).toBe(true);
}

/** 使用者選單裡的頁面 (設定、系統、稽核紀錄) */
export async function openUserPage(page: Page, name: "設定" | "系統" | "稽核紀錄"): Promise<void> {
  await page.getByRole("button", { name: "使用者選單" }).click();
  await page.getByRole("menuitem", { name }).click();
}

/** Agent 與 Environment：由設定的子選單進入 */
export async function openSettingsLink(page: Page, name: "管理 Agent" | "管理 Environment"): Promise<void> {
  await openUserPage(page, "設定");
  await page.getByRole("navigation", { name: "設定" }).getByRole("link", { name }).click();
}
