// GitLab 頁 (docs/web/gitlab.md)：清單的搜尋、卡片與選取，詳細的分頁、草稿、送出中的按鈕與讀取失敗。
// GitLab 的內容以 page.route 提供 (假伺服器只有清單)。

import { expect, test, type Page, type Route } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

const AT = "2026-01-02T03:04:05Z";
const row = (iid: number, over: object = {}) => ({
  kind: "mr", project_id: 7, path: "group/app", iid, title: `項目 ${iid}`, author: "alice", untrusted: false, state: "opened", draft: false, labels: [], user_notes_count: 0,
  updated_at: AT, web_url: `https://gitlab.example.com/group/app/-/merge_requests/${iid}`, task: null, news: null, watched: false, ...over,
});
const note = (id: number, body: string) => ({ note_id: id, author: "alice", untrusted: false, created_at: AT, body });
const overview = (over: object = {}) => ({
  kind: "mr", project_id: 7, path: "group/app", iid: 1, title: "修正登入", state: "opened", author: "alice", untrusted: false, created_at: AT, updated_at: AT, description: "說明", description_truncated: false, description_stripped: false,
  labels: [], assignees: [], reviewers: [], milestone: null, user_notes_count: 2, web_url: "https://gitlab.example.com/group/app/-/merge_requests/1", draft: false, source_branch: "f", target_branch: "main",
  sha: "a".repeat(40), detailed_merge_status: "mergeable", has_conflicts: false, blocking_discussions_resolved: true, head_pipeline: null, approved_by: [], approvals_required: 0, approvals_left: 0,
  discussions: [
    { discussion_id: "d1", resolvable: true, resolved: false, notes: [note(1, "第一串")] },
    { discussion_id: "d2", resolvable: true, resolved: false, notes: [note(2, "第二串")] },
  ],
  page: 1, next_page: null, ...over,
});

const json = (r: Route, body: unknown, status = 200) => r.fulfill({ status, json: body });

/** 詳細的 API：各分頁的回應可換 (`sections`)；`gate` 有值時 update 等它完成 */
async function item(page: Page) {
  const s = {
    sections: { overview: () => overview(), commits: () => ({ items: [], next_page: null }), pipelines: () => ({ items: [], jobs: [], jobs_more: false }), changes: () => ({ items: [], next_page: null }) } as Record<string, (u: URL) => unknown>,
    gets: [] as string[],
    updates: [] as Record<string, unknown>[],
    gate: null as Promise<void> | null,
    watched: [] as object[],
  };
  await page.route(/\/api\/gitlab\/item\?/, (r) => {
    const u = new URL(r.request().url());
    const name = u.searchParams.get("section")!;
    s.gets.push(name);
    const v = s.sections[name]?.(u);
    return v === undefined ? json(r, { error: "oberon is not connected" }, 502) : json(r, v);
  });
  await page.route("**/api/gitlab/update", async (r) => {
    s.updates.push(r.request().postDataJSON() as Record<string, unknown>);
    await s.gate;
    return json(r, {});
  });
  await page.route("**/api/gitlab/seen", (r) => json(r, {}));
  await page.route("**/api/gitlab/watch", (r) => {
    if (r.request().method() === "GET") return json(r, { items: s.watched });
    const b = r.request().postDataJSON() as { kind: string; project: number; iid: number; watch: boolean };
    s.watched = b.watch ? [{ kind: b.kind, project_id: b.project, iid: b.iid, added_ms: 1, state: {}, news: null, news_ms: null, task: null }] : [];
    return json(r, {});
  });
  return s;
}

/** 開啟詳細；回傳側邊欄 */
async function open(page: Page, kind: "mr" | "issue" = "mr") {
  await page.goto(`/#/gitlab?kind=${kind}&item=${encodeURIComponent(kind === "mr" ? "7!1" : "7#1")}`);
  const blade = page.locator(".gl-detail");
  await expect(blade.getByRole("heading", { name: "修正登入" })).toBeVisible();
  return blade;
}

const gate = () => {
  let done = () => {};
  const p = new Promise<void>((res) => (done = res));
  return { p, done };
};

test("詳細：換分頁再回來，打到一半的留言與回覆還在；分頁可用方向鍵切換", async ({ page }) => {
  await login(page);
  await item(page);
  const d = await open(page);
  await d.getByRole("button", { name: "回覆" }).first().click();
  await d.locator("textarea").first().fill("回覆的草稿");
  await d.locator("textarea").last().fill("留言的草稿");
  const tab = (name: string) => d.getByRole("tab", { name, exact: true });
  await tab("概要").focus();
  await page.keyboard.press("ArrowRight");
  await expect(tab("Commits")).toBeFocused();
  await expect(tab("Commits")).toHaveAttribute("aria-selected", "true");
  await expect(d.getByRole("tabpanel", { name: "Commits" })).toBeVisible();
  await expect(d.getByText("第一串")).toBeHidden();
  await page.keyboard.press("End");
  await expect(tab("uran")).toBeFocused();
  // Alt+←、Cmd+← 是瀏覽器的上一頁：不切換分頁，也不攔下
  for (const k of ["altKey", "metaKey", "ctrlKey"]) {
    const kept = await tab("uran").evaluate((e, key) => e.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true, cancelable: true, [key]: true })), k);
    expect(kept, k).toBe(true);
  }
  await expect(tab("uran")).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("ArrowRight");
  await expect(tab("概要")).toBeFocused();
  // Tab 只停在目前的分頁
  await expect(d.locator('[role="tab"][tabindex="0"]')).toHaveCount(1);
  await expect(d.locator("textarea").first()).toHaveValue("回覆的草稿");
  await expect(d.locator("textarea").last()).toHaveValue("留言的草稿");
});

test("詳細：下一頁的討論讀取失敗時，已顯示的內容與草稿留著，可重試", async ({ page }) => {
  await login(page);
  const s = await item(page);
  let fail = true;
  s.sections.overview = (u) => {
    if (u.searchParams.get("page") === "2") return fail ? undefined : overview({ page: 2, discussions: [{ discussion_id: "d3", resolvable: false, resolved: false, notes: [note(3, "第三串")] }] });
    return overview({ next_page: 2 });
  };
  const d = await open(page);
  await d.locator("textarea").last().fill("留言的草稿");
  await d.getByRole("button", { name: "下一頁的討論" }).click();
  await expect(d.getByRole("button", { name: "重試" })).toBeVisible();
  await expect(d.getByRole("heading", { name: "修正登入" })).toBeVisible();
  await expect(d.getByRole("button", { name: "回到第一頁" })).toBeVisible();
  fail = false;
  await d.getByRole("button", { name: "重試" }).click();
  await expect(d.getByText("第三串")).toBeVisible();
  await expect(d.locator("textarea").last()).toHaveValue("留言的草稿");
});

test("詳細：第一次讀取失敗可重試", async ({ page }) => {
  await login(page);
  const s = await item(page);
  const ok = s.sections.overview!;
  s.sections.overview = () => undefined;
  await page.goto(`/#/gitlab?kind=mr&item=${encodeURIComponent("7!1")}`);
  const retry = page.locator(".blade").getByRole("button", { name: "重試" });
  await expect(retry).toBeVisible();
  s.sections.overview = ok;
  await retry.click();
  await expect(page.locator(".gl-detail").getByRole("heading", { name: "修正登入" })).toBeVisible();
});

test("詳細：送出時只有按下的按鈕轉圈，其他停用，不重複送出", async ({ page }) => {
  await login(page);
  const s = await item(page);
  const d = await open(page);
  const g = gate();
  s.gate = g.p;
  const solve = d.getByRole("button", { name: "解決", exact: true });
  await solve.first().click();
  await expect(solve.first()).toHaveAttribute("aria-busy", "true");
  await expect(solve.nth(1)).toBeDisabled();
  await expect(solve.nth(1)).not.toHaveAttribute("aria-busy", "true");
  for (const name of ["Approve", "Unapprove", "標為 Draft", "關閉"]) await expect(d.getByRole("button", { name, exact: true }), name).toBeDisabled();
  g.done();
  await expect(solve.first()).toBeEnabled();
  expect(s.updates).toHaveLength(1);
  // 對話框的「儲存」送出中也停用
  const g2 = gate();
  s.gate = g2.p;
  await d.getByRole("button", { name: "編輯標題與描述" }).click();
  const dlg = page.getByRole("dialog", { name: /編輯/ });
  await dlg.getByLabel("標題").fill("新的標題");
  const save = dlg.getByRole("button", { name: "儲存" });
  await save.click();
  await expect(save).toBeDisabled();
  g2.done();
  await expect(dlg).toHaveCount(0);
  expect(s.updates).toHaveLength(2);
});

test("詳細：pipeline 重新執行後重讀，可手動重新整理；沒有資料與讀取失敗分開顯示", async ({ page }) => {
  await login(page);
  const s = await item(page);
  let status = "failed";
  s.sections.pipelines = () => ({ items: [{ id: 5, status, sha: "b".repeat(40), created_at: AT }], jobs: [], jobs_more: false });
  s.sections.changes = () => undefined;
  const d = await open(page);
  await d.getByRole("tab", { name: "Pipelines" }).click();
  const retry = d.getByRole("button", { name: "重新執行" });
  await expect(retry).toBeVisible();
  const reads = () => s.gets.filter((x) => x === "pipelines").length;
  const before = reads();
  status = "running";
  await retry.click();
  await expect.poll(reads).toBeGreaterThan(before);
  await expect(d.locator(".gl-pl")).toHaveClass(/gl-pl-running/);
  const again = reads();
  await d.getByRole("button", { name: "重新整理" }).last().click();
  await expect.poll(reads).toBeGreaterThan(again);
  await d.getByRole("tab", { name: "Commits" }).click();
  await expect(d.getByText("沒有 commit")).toBeVisible();
  await d.getByRole("tab", { name: "變更" }).click();
  await expect(d.getByText("沒有變更")).toHaveCount(0);
  s.sections.changes = () => ({ items: [], next_page: null });
  await d.getByRole("button", { name: "重試" }).click();
  await expect(d.getByText("沒有變更")).toBeVisible();
});

test("詳細：☆ 追蹤與取消", async ({ page }) => {
  await login(page);
  await item(page);
  const d = await open(page);
  await d.getByRole("button", { name: "追蹤", exact: true }).click();
  await expect(d.getByRole("button", { name: "取消追蹤" })).toHaveAttribute("aria-pressed", "true");
  await d.getByRole("button", { name: "取消追蹤" }).click();
  await expect(d.getByRole("button", { name: "追蹤", exact: true })).toBeVisible();
});

test("Issue：讀不到分支前綴時說明原因並可重試，讀到前「建立分支與 MR」停用", async ({ page }) => {
  await login(page);
  const s = await item(page);
  s.sections.overview = () => overview({ kind: "issue", discussions: [] });
  let fail = true;
  await page.route("**/api/stream", (r) => r.abort());
  await page.route("**/api/settings/config", (r) => (fail ? json(r, { error: "core is not connected" }, 502) : r.fallback()));
  const d = await open(page, "issue");
  const btn = d.getByRole("button", { name: "建立分支與 MR" });
  await expect(d.getByText(/讀不到分支前綴的設定/)).toBeVisible();
  await expect(btn).toBeDisabled();
  fail = false;
  await d.getByRole("button", { name: "重試" }).click();
  await btn.click();
  await expect(page.getByRole("dialog", { name: /建立分支/ })).toBeVisible();
});

test("清單：搜尋停止輸入後才查一次", async ({ page }) => {
  await login(page);
  const qs: string[] = [];
  await page.route(/\/api\/gitlab\/list\?/, (r) => {
    qs.push(new URL(r.request().url()).searchParams.get("q") ?? "");
    return json(r, { items: [row(1)], page: 1, next_page: null });
  });
  await page.goto("/#/gitlab?kind=mr");
  await expect(page.locator("table.gl-list tbody tr")).toHaveCount(1);
  const box = page.getByPlaceholder("搜尋標題與描述");
  await box.pressSequentially("login error", { delay: 30 });
  await expect.poll(() => qs.at(-1)).toBe("login error");
  expect([...new Set(qs)].filter((q) => q !== "")).toEqual(["login error"]);
  await expect(box).toHaveValue("login error");
  await expect(page).toHaveURL(/q=login/);
});

test("清單：讀取失敗顯示原因與重試，不是「沒有資料」", async ({ page }) => {
  await login(page);
  let fail = true;
  await page.route(/\/api\/gitlab\/list\?/, (r) => (fail ? json(r, { error: "oberon is not connected" }, 502) : json(r, { items: [row(1)], page: 1, next_page: null })));
  await page.goto("/#/gitlab?kind=mr");
  const table = page.locator("table.gl-list");
  await expect(table.getByText("讀取失敗")).toBeVisible();
  fail = false;
  await table.getByRole("button", { name: "重試" }).click();
  await expect(table.getByText("項目 1")).toBeVisible();
});

test("清單：選滿 50 個後其他勾選框停用，已選的不變", async ({ page }) => {
  await login(page);
  await page.route(/\/api\/gitlab\/list\?/, (r) => json(r, { items: Array.from({ length: 52 }, (_, i) => row(i + 1)), page: 1, next_page: null }));
  await page.goto("/#/gitlab?kind=mr");
  // 這頁有 52 個：選到 50 為止，表頭的勾選框不會變成勾選 (不用 check())
  await page.getByRole("checkbox", { name: "選取這頁可分派的項目" }).click();
  await expect(page.getByRole("button", { name: "分派給 Agent (50)" })).toBeVisible();
  await expect(page.getByText("一次最多 50 個")).toBeVisible();
  const box = (n: number) => page.getByRole("checkbox", { name: `選取 group/app!${n}`, exact: true });
  await expect(box(51)).toBeDisabled();
  await box(1).uncheck();
  await expect(box(51)).toBeEnabled();
  await box(51).check();
  await expect(page.getByRole("button", { name: "分派給 Agent (50)" })).toBeVisible();
});

test("卡片：某一頁讀取失敗時可重試；重新整理從第一頁重讀；可追蹤", async ({ page }) => {
  await login(page);
  await page.addInitScript(() => localStorage.setItem("uran.gitlab.view", "cards"));
  await item(page);
  let fail = true;
  let title = "舊標題";
  await page.route(/\/api\/gitlab\/list\?/, (r) => {
    const p = Number(new URL(r.request().url()).searchParams.get("page") || "1");
    if (p === 2 && fail) return json(r, { error: "oberon is not connected" }, 502);
    return json(r, { items: p === 1 ? [row(1, { title })] : [row(2)], page: p, next_page: p === 1 ? 2 : null });
  });
  await page.goto("/#/gitlab?kind=mr");
  await page.reload();
  const cards = page.locator(".gl-cards article");
  const more = page.locator(".gl-more");
  await expect(more.getByText("讀取失敗")).toBeVisible();
  await expect(more).not.toContainText("已到底");
  await expect(cards).toHaveCount(1);
  fail = false;
  await more.getByRole("button", { name: "重試" }).click();
  await expect(cards).toHaveCount(2);
  await expect(more).toContainText("已到底");
  // 第一頁的卡片也更新
  title = "新標題";
  await page.locator("main").getByRole("button", { name: "重新整理" }).first().click();
  await expect(cards.first()).toContainText("新標題");
  await cards.first().getByRole("button", { name: "追蹤", exact: true }).click();
  await expect(cards.first().getByRole("button", { name: "取消追蹤" })).toBeVisible();
});
