// GitLab 頁 (docs/web/gitlab.md)：清單的搜尋、卡片與選取，詳細的分頁、草稿、送出中的按鈕與讀取失敗。
// GitLab 的內容以 page.route 提供 (假伺服器只有清單)。

import { expect, test, type Locator, type Page, type Route } from "@playwright/test";

async function login(page: Page) {
  await page.goto("/");
  await page.getByLabel("帳號").fill("uran");
  await page.getByLabel("密碼").fill("correct horse battery");
  await page.getByRole("button", { name: "登入" }).click();
  await expect(page.locator("#main")).toBeVisible();
}

const AT = "2026-01-02T03:04:05Z";
/** 對話框的清單和搜尋框一樣寬 (名稱沒有被切掉) */
const wide = async (dialog: Locator) => {
  const [list, box] = [await dialog.locator(".gl-pick").boundingBox(), await dialog.getByRole("searchbox").boundingBox()];
  expect(list!.width).toBeGreaterThanOrEqual(box!.width);
};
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

test("詳細：在 fork 執行的 pipeline 標示出來，不能重新執行", async ({ page }) => {
  await login(page);
  const s = await item(page);
  s.sections.pipelines = () => ({ items: [{ id: 5, status: "failed", sha: "b".repeat(40), created_at: AT, fork: true }], jobs: [], jobs_more: false });
  const d = await open(page);
  await d.getByRole("tab", { name: "Pipelines" }).click();
  await expect(d.getByText("在 fork 執行")).toBeVisible();
  await expect(d.getByRole("button", { name: "重新執行" })).toHaveCount(0);
});

test("詳細：讀不到 job 時照列 pipeline，說明缺的權限", async ({ page }) => {
  await login(page);
  const s = await item(page);
  s.sections.pipelines = () => ({ items: [{ id: 5, status: "success", sha: "b".repeat(40), created_at: AT }], jobs: [], jobs_more: false, jobs_error: "GET /projects/1/pipelines/5/jobs?per_page=100: HTTP 403" });
  const d = await open(page);
  await d.getByRole("tab", { name: "Pipelines" }).click();
  await expect(d.locator(".gl-pl")).toHaveClass(/gl-pl-success/);
  await expect(d.getByText("確認 bot token 有 Pipeline 讀取權限")).toBeVisible();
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
  await d.getByRole("button", { name: "重新整理" }).click();
  await expect.poll(reads).toBeGreaterThan(again);
  await d.getByRole("tab", { name: "Commits" }).click();
  await expect(d.getByText("沒有 commit")).toBeVisible();
  await d.getByRole("tab", { name: "變更" }).click();
  // 先等到第一次讀取失敗，再換成讀得到
  await expect(d.getByRole("button", { name: "重試" })).toBeVisible();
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

test("回覆：每一串各自的草稿、焦點進輸入框、展開狀態；內容不合格時說明原因，送出前轉成 NFC", async ({ page }) => {
  await login(page);
  const s = await item(page);
  const d = await open(page);
  const reply = (n: number) => d.locator(".gl-thread").nth(n).getByRole("button", { name: "回覆", exact: true }).first();
  const text = d.getByRole("textbox", { name: "回覆內容" });
  await reply(0).focus();
  await expect(reply(0)).toHaveAttribute("aria-expanded", "false");
  await page.keyboard.press("Enter");
  await expect(text).toBeFocused();
  await expect(reply(0)).toHaveAttribute("aria-expanded", "true");
  await text.fill("第一串的草稿");
  await reply(1).click();
  await expect(text).toHaveValue("");
  await text.fill("第二串的草稿");
  await reply(0).click();
  await expect(text).toHaveValue("第一串的草稿");
  // 組合 emoji 含零寬字元：不送出，寫出原因
  await text.fill("👩\u200d💻");
  const send = d.locator(".gl-thread").first().locator("form").getByRole("button", { name: "回覆" });
  await send.click();
  await expect(d.getByRole("alert")).toHaveText("不可包含零寬字元");
  expect(s.updates).toHaveLength(0);
  await text.fill("cafe\u0301");
  await send.focus();
  await page.keyboard.press("Enter");
  await expect(text).toHaveCount(0);
  expect(s.updates[0]!.body).toBe("caf\u00e9");
  // 送出後焦點回到「回覆」
  await expect(reply(0)).toBeFocused();
});

test("已解決的討論：同一顆按鈕展開與收合，焦點不動", async ({ page }) => {
  await login(page);
  const s = await item(page);
  s.sections.overview = () => overview({ discussions: [{ discussion_id: "d1", resolvable: true, resolved: true, notes: [note(1, "第一串")] }] });
  const d = await open(page);
  const fold = d.getByRole("button", { name: "已解決的討論 (1 則)" });
  await expect(fold).toHaveAttribute("aria-expanded", "false");
  await fold.focus();
  await page.keyboard.press("Enter");
  await expect(d.getByText("第一串")).toBeVisible();
  await expect(fold).toHaveAttribute("aria-expanded", "true");
  await expect(fold).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(d.getByText("第一串")).toHaveCount(0);
});

test("解決討論後收合，焦點在展開的按鈕", async ({ page }) => {
  await login(page);
  const s = await item(page);
  let resolved = false;
  s.sections.overview = () => overview({ discussions: [{ discussion_id: "d1", resolvable: true, resolved, notes: [note(1, "第一串")] }] });
  const d = await open(page);
  await d.getByRole("button", { name: "解決", exact: true }).focus();
  resolved = true;
  await page.keyboard.press("Enter");
  await expect(d.getByRole("button", { name: "已解決的討論 (1 則)" })).toBeFocused();
});

test("編輯對話框：標題按 Enter 送出；描述超過 64 KiB 時說明原因", async ({ page }) => {
  await login(page);
  const s = await item(page);
  const d = await open(page);
  await d.getByRole("button", { name: "編輯標題與描述" }).click();
  const dlg = page.getByRole("dialog", { name: "編輯標題與描述" });
  await dlg.getByLabel("描述").fill("中".repeat(21846));
  await expect(dlg.getByRole("alert")).toHaveText("不可超過 65536 bytes");
  await expect(dlg.getByRole("button", { name: "儲存" })).toBeDisabled();
  await dlg.getByLabel("描述").fill("說明");
  await dlg.getByLabel("標題").fill("新的標題");
  await page.keyboard.press("Enter");
  await expect(dlg).toHaveCount(0);
  expect(s.updates).toEqual([expect.objectContaining({ action: "edit", title: "新的標題" })]);
  expect(s.updates[0]).not.toHaveProperty("description");
});

test("uran 分頁：待核准顯示中文名稱，連到核准頁的那一筆", async ({ page }) => {
  await page.request.get("/__e2e/approvals?more=1");
  await login(page);
  const s = await item(page);
  s.sections.uran = () => ({ tasks: [], approvals: [{ id: 13, action: "gitlab create_mr", summary: "open MR", agent: "main", task_id: 0, status: "pending", created: AT, expires: AT }] });
  const d = await open(page);
  await d.getByRole("tab", { name: "uran", exact: true }).click();
  await expect(d.getByText("開 MR")).toBeVisible();
  await d.getByRole("link", { name: "#13" }).click();
  await expect(page.locator(".ap-card")).toHaveCount(1);
  await expect(page.locator(".ap-card")).toContainText("開 MR");
  await page.request.get("/__e2e/approvals?reset=1");
});

test("手機的詳細：分頁名稱在同一行，不折成直排", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await item(page);
  await login(page);
  const blade = await open(page);
  const tabs = blade.locator(".gl-tabs .tab");
  for (const t of await tabs.all()) expect((await t.boundingBox())!.height).toBeLessThan(48);
  expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBeLessThanOrEqual(0);
});

test("草稿：換到別的項目或換頁再回來，留言與回覆還在", async ({ page }) => {
  await item(page);
  await login(page);
  await page.goto("/#/gitlab?item=7!1");
  const note = page.getByRole("textbox", { name: "留言", exact: true });
  await note.fill("打到一半的留言");
  await page.getByRole("button", { name: "回覆", exact: true }).first().click();
  await page.getByRole("textbox", { name: "回覆內容" }).fill("打到一半的回覆");
  await page.goto("/#/gitlab?item=7!2");
  await expect(note).toHaveValue("");
  await page.goto("/#/tasks");
  await expect(note).toHaveCount(0);
  await page.goto("/#/gitlab?item=7!1");
  await expect(note).toHaveValue("打到一半的留言");
  await page.getByRole("button", { name: "回覆", exact: true }).first().click();
  await expect(page.getByRole("textbox", { name: "回覆內容" })).toHaveValue("打到一半的回覆");
});

test("留言：送出期間接著打的字不清掉；失敗時還原送出的內容", async ({ page }) => {
  const s = await item(page);
  await login(page);
  await page.goto("/#/gitlab?item=7!1");
  const note = page.getByRole("textbox", { name: "留言", exact: true });
  const send = page.getByRole("button", { name: "留言", exact: true });
  let open = () => {};
  s.gate = new Promise((r) => (open = r));
  await note.fill("第一則");
  await send.click();
  await expect(note).toHaveValue("");
  await note.pressSequentially("接著打的字");
  open();
  await expect(page.locator(".toast-t")).toHaveText("已留言");
  await expect(note).toHaveValue("接著打的字");
  expect(s.updates.map((u) => u.body)).toEqual(["第一則"]);
  await page.route("**/api/gitlab/update", (r) => json(r, { error: "oberon is not connected" }, 502));
  await send.click();
  await expect(page.locator(".gl-detail").getByRole("alert").or(page.locator("#toasts [role=alert]")).first()).toBeVisible();
  await expect(note).toHaveValue("接著打的字");
});

test("留言像金鑰：指出位置並詢問；取消保留草稿，改過內容要重新確認，確認後送出", async ({ page }) => {
  const s = await item(page);
  await page.route("**/api/gitlab/update", (r) => {
    const b = r.request().postDataJSON() as { body: string; confirm?: string };
    s.updates.push(b);
    const line = b.body.split("\n").findIndex((l) => l.includes("glpat-")) + 1;
    const confirm = String(line).repeat(64);
    if (line === 0 || b.confirm === confirm) return json(r, { ok: true });
    return json(r, { error: "the text looks like it contains a key; confirm to send it anyway", key_warning: { confirm, hits: [{ field: "body", line, kind: "glpat-" }], total: 1 } }, 409);
  });
  await login(page);
  await page.goto("/#/gitlab?item=7!1");
  const note = page.getByRole("textbox", { name: "留言", exact: true });
  const send = page.getByRole("button", { name: "留言", exact: true });
  const ask = page.getByRole("dialog", { name: "內容像金鑰" });
  await note.fill("範例：\nglpat-example");
  await send.click();
  await expect(ask).toContainText("留言第 2 行");
  await expect(ask).toContainText("glpat-");
  await expect(ask).not.toContainText("example");
  await ask.getByRole("button", { name: "取消" }).click();
  await expect(ask).toHaveCount(0);
  await expect(note).toHaveValue("範例：\nglpat-example");
  await expect(page.getByText("沒有送出，內容保留在畫面上").first()).toBeVisible();
  // 改過內容：再問一次，位置是新的；換頁視為取消，回來草稿還在
  await note.fill("glpat-example");
  await send.click();
  await expect(ask).toContainText("留言第 1 行");
  await page.evaluate(() => (location.hash = "#/tasks"));
  await expect(ask).toHaveCount(0);
  await page.goto("/#/gitlab?item=7!1");
  await expect(note).toHaveValue("glpat-example");
  expect(s.updates.every((u) => !("confirm" in u))).toBe(true);
  await send.click();
  await ask.getByRole("button", { name: "仍要送出" }).click();
  await expect(page.locator(".toast-t").filter({ hasText: "已留言" })).toBeVisible();
  await expect(note).toHaveValue("");
  expect(s.updates.at(-1)).toMatchObject({ body: "glpat-example", confirm: "1".repeat(64) });
  expect(s.updates).toHaveLength(4);
});

test("編輯標題與描述：內容像金鑰時取消，對話框與修改都保留", async ({ page }) => {
  await item(page);
  await page.route("**/api/gitlab/update", (r) => json(r, { error: "the text looks like it contains a key; confirm to send it anyway", key_warning: { confirm: "2".repeat(64), hits: [{ field: "description", line: 1, kind: "glpat-" }], total: 1 } }, 409));
  await login(page);
  await page.goto("/#/gitlab?item=7!1");
  await page.getByRole("button", { name: "編輯標題與描述" }).click();
  const dialog = page.getByRole("dialog", { name: "編輯標題與描述" }).first();
  await dialog.getByLabel("描述").fill("glpat-example");
  await dialog.getByRole("button", { name: "儲存" }).click();
  const ask = page.getByRole("dialog", { name: "內容像金鑰" });
  await expect(ask).toContainText("描述第 1 行");
  await page.keyboard.press("Escape");
  await expect(ask).toHaveCount(0);
  await expect(dialog.getByLabel("描述")).toHaveValue("glpat-example");
});

test("編輯標題與描述：改過後按 Esc 或取消先問，沒改直接關閉", async ({ page }) => {
  await item(page);
  await login(page);
  await page.goto("/#/gitlab?item=7!1");
  const edit = page.getByRole("button", { name: "編輯標題與描述" });
  const dialog = page.getByRole("dialog", { name: "編輯標題與描述" }).first();
  await edit.click();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await edit.click();
  await dialog.getByLabel("描述").fill("改到一半");
  await page.keyboard.press("Escape");
  const ask = page.getByRole("dialog").filter({ hasText: "放棄這次的修改？" });
  await ask.getByRole("button", { name: "取消" }).click();
  await expect(dialog.getByLabel("描述")).toHaveValue("改到一半");
  await dialog.getByRole("button", { name: "取消" }).click();
  await ask.getByRole("button", { name: "放棄修改" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("批次分派：讀不到 Agent 清單時說明原因並可重試", async ({ page }) => {
  await page.route("**/api/gitlab/list?*", (r) => json(r, { items: [row(1)], page: 1, next_page: null }));
  await login(page);
  await page.goto("/#/gitlab");
  let fail = true;
  await page.route("**/api/agents", (r) => (fail ? json(r, { error: "core is not connected" }, 502) : r.continue()));
  await page.getByRole("checkbox", { name: "選取 group/app!1" }).check();
  await page.getByRole("button", { name: /^分派給 Agent/ }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("alert")).toContainText("讀不到 Agent 清單");
  await expect(dialog.getByRole("button", { name: "分派", exact: true })).toBeDisabled();
  fail = false;
  await dialog.getByRole("button", { name: "重試" }).click();
  await expect(dialog.getByRole("alert")).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: "分派", exact: true })).toBeEnabled();
});

test("Labels：超過 20 個時說明原因，沒有符合與讀取失敗分開顯示", async ({ page }) => {
  const s = await item(page);
  const all = Array.from({ length: 25 }, (_, i) => ({ name: `label-${i}`, description: "", color: "#fff" }));
  s.sections.labels = (u) => ({ items: all.filter((l) => l.name.includes(u.searchParams.get("search") ?? u.searchParams.get("q") ?? "")), more: false });
  await login(page);
  await page.goto("/#/gitlab?item=7!1");
  await page.locator(".gl-attr").filter({ hasText: "Labels" }).getByRole("button", { name: "編輯" }).click();
  const dialog = page.getByRole("dialog", { name: "Labels" });
  const save = dialog.getByRole("button", { name: "儲存" });
  await expect(dialog.getByRole("checkbox")).toHaveCount(25);
  await wide(dialog);
  for (let i = 0; i < 20; i++) await dialog.getByRole("checkbox").nth(i).check();
  await expect(save).toBeEnabled();
  await dialog.getByRole("checkbox").nth(20).check();
  await expect(save).toBeDisabled();
  await expect(dialog.getByRole("alert")).toHaveText(/一次最多改 20 個 \(目前 21 個\)/);
  await dialog.getByPlaceholder("搜尋 label").fill("zzz");
  await expect(dialog.getByText("沒有符合的 label")).toBeVisible();
  delete s.sections.labels;
  await dialog.getByPlaceholder("搜尋 label").fill("label-1");
  await expect(dialog.getByRole("button", { name: "重試" })).toBeVisible();
});

test("☆：以鍵盤切換後焦點留在按鈕；清單的時間每分鐘前進", async ({ page }) => {
  await page.clock.install({ time: new Date("2026-01-02T03:18:05Z") });
  await item(page);
  await page.route("**/api/gitlab/list?*", (r) => json(r, { items: [row(1)], page: 1, next_page: null }));
  await login(page);
  await page.goto("/#/gitlab");
  const line = page.locator(".gl-list tbody tr").filter({ hasText: "項目 1" });
  await expect(line).toContainText("14 分前");
  await line.getByRole("button", { name: "追蹤" }).focus();
  await page.keyboard.press("Enter");
  await expect(page.locator(".toast-t")).toHaveText("已加入追蹤");
  await expect(line.locator(".gl-star")).toBeFocused();
  await page.clock.fastForward("01:00:00");
  await expect(line).toContainText("1 小時前");
});

test("指派給 Agent：讀取清單時就開啟，焦點在 Agent，預設立即開始並記住上次選的 Agent", async ({ page, request }) => {
  await request.get("/__e2e/queue?agents=reviewer");
  await login(page);
  await item(page);
  await open(page);
  const assign = page.getByRole("button", { name: "指派給 Agent" });
  await expect(assign).toBeVisible();
  await request.get("/__e2e/delay?method=GET&path=/api/agents&ms=700");
  await assign.click();
  const dlg = page.getByRole("dialog", { name: "指派給 Agent" });
  const agent = dlg.getByRole("combobox", { name: "Agent" });
  await expect(agent).toContainText("讀取中", { timeout: 500 });
  await expect(agent).toBeFocused();
  await expect(dlg.getByRole("checkbox", { name: "建立後立即開始" })).toBeChecked();
  await request.get("/__e2e/delay?clear=1");
  await agent.click();
  await page.getByRole("option", { name: "reviewer" }).click();
  await dlg.getByLabel(/^內容/).fill("看一下");
  await page.keyboard.press("Escape");
  await page.getByText("放棄這次的修改？").waitFor();
  await page.getByRole("button", { name: "取消" }).last().click();
  const sent = page.waitForRequest((r) => r.url().endsWith("/api/tasks/mr"));
  await dlg.getByRole("button", { name: "指派", exact: true }).click();
  expect((await sent).postDataJSON()).toMatchObject({ project: "7", agent: "reviewer", start: true, body: "看一下" });
  await expect(page).toHaveURL(/#\/tasks\?id=/);
  // 確認中的任務：看得到指派給誰，還不能開始
  const task = page.locator(".blade");
  await expect(task.getByText("指派給 reviewer")).toBeVisible();
  await expect(task.getByRole("button", { name: "立即開始" })).toBeDisabled();
  await expect(task.getByText("正在向 GitLab 確認這個項目，確認後才能開始")).toBeVisible();

  await open(page);
  await assign.click();
  await expect(agent).toContainText("reviewer");
  // 沒有改內容：直接關閉
  await page.keyboard.press("Escape");
  await expect(dlg).toHaveCount(0);
});

const STALE = { error: "conflict: changed on GitLab since it was opened; reload" };

test("編輯標題與描述：開啟後 GitLab 上有更新時重讀；只有同一欄位被改才確認", async ({ page }) => {
  await login(page);
  const s = await item(page);
  const d = await open(page);
  let now = overview();
  s.sections.overview = () => now;
  // 伺服器比對 updated_at，不同時拒絕 (oberon)
  const sent: Record<string, unknown>[] = [];
  await page.route("**/api/gitlab/update", (r) => {
    const b = r.request().postDataJSON() as Record<string, unknown>;
    sent.push(b);
    return b.updated_at === now.updated_at ? json(r, {}) : json(r, STALE, 409);
  });
  const edit = d.getByRole("button", { name: "編輯標題與描述" });
  const dlg = page.getByRole("dialog", { name: "編輯標題與描述" }).first();
  const save = dlg.getByRole("button", { name: "儲存", exact: true });

  // 別人只是留言：重讀後直接再存一次
  await edit.click();
  await dlg.getByLabel("描述").fill("我的描述");
  now = overview({ updated_at: "2026-01-02T04:00:00Z" });
  await save.click();
  await expect(page.locator("#toasts").getByRole("alert")).toContainText("GitLab 上已有更新");
  await expect(dlg.getByLabel("描述")).toHaveValue("我的描述");
  await save.click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(sent.at(-1)).toMatchObject({ description: "我的描述", updated_at: now.updated_at });
  expect(sent.at(-1)).not.toHaveProperty("title");

  // 別人改了同一欄位與標題：標題跟著更新，描述列出兩邊再確認
  await edit.click();
  await dlg.getByLabel("描述").fill("我的描述");
  now = overview({ updated_at: "2026-01-02T05:00:00Z", title: "別人的標題", description: "別人的描述" });
  await save.click();
  await expect(dlg.getByLabel("標題")).toHaveValue("別人的標題");
  await expect(dlg.getByText("「描述」在你編輯時已在別處改過")).toBeVisible();
  const n = sent.length;
  await save.click();
  const ask = page.getByRole("dialog", { name: "蓋掉別處的修改" });
  await expect(ask).toContainText("別人的描述");
  await expect(ask).toContainText("我的描述");
  expect(sent.length).toBe(n);
  await ask.getByRole("button", { name: "蓋掉並儲存" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(sent.at(-1)).toMatchObject({ description: "我的描述", updated_at: now.updated_at });
  expect(sent.at(-1)).not.toHaveProperty("title");
});

test("詳細：分頁寫進網址，重新整理後還在；換項目回到概要；變更分頁用整個寬度", async ({ page }) => {
  await login(page);
  await item(page);
  await page.route(/\/api\/gitlab\/list\?/, (r) => json(r, { items: [row(1), row(2)], page: 1, next_page: null }));
  const d = await open(page);
  const side = d.getByRole("complementary", { name: "屬性" });
  await expect(side).toBeVisible();
  await d.getByRole("tab", { name: "變更" }).click();
  await expect(page).toHaveURL(/item=7!1&tab=changes$/);
  await expect(side).toBeHidden();
  const [main, body] = [await d.getByRole("tabpanel").boundingBox(), await d.boundingBox()];
  expect(main!.width).toBeGreaterThan(body!.width - 2);
  await page.reload();
  await expect(d.getByRole("tab", { name: "變更" })).toHaveAttribute("aria-selected", "true");
  await page.locator(".gl-list").getByRole("link", { name: "項目 2" }).click();
  await expect(page).toHaveURL(/item=7!2$/);
  await expect(d.getByRole("tab", { name: "概要" })).toHaveAttribute("aria-selected", "true");
});

test("詳細：面板窄時屬性接在內容下面 (依面板寬度，不是視窗)", async ({ page }) => {
  await page.setViewportSize({ width: 1000, height: 800 });
  await login(page);
  await item(page);
  const d = await open(page);
  const main = (await d.getByRole("tabpanel").boundingBox())!;
  const side = (await d.getByRole("complementary", { name: "屬性" }).boundingBox())!;
  expect(side.y).toBeGreaterThanOrEqual(main.y + main.height);
});

test("Issue 設為機密後關閉面板、重讀清單並通知", async ({ page }) => {
  await login(page);
  const s = await item(page);
  let lists = 0;
  await page.route(/\/api\/gitlab\/list\?/, (r) => (lists++, json(r, { items: [], page: 1, next_page: null })));
  s.sections.overview = () => overview({ kind: "issue" });
  const d = await open(page, "issue");
  await d.getByRole("button", { name: "設為機密" }).click();
  const [gets, before] = [s.gets.length, lists];
  await page.getByRole("dialog").getByRole("button", { name: "設為機密" }).click();
  await expect(d).toHaveCount(0);
  await expect(page.locator("#toasts")).toContainText("group/app#1 已設為機密");
  await expect(page).toHaveURL(/#\/gitlab\?kind=issue$/);
  await expect.poll(() => lists).toBeGreaterThan(before);
  expect(s.gets.length).toBe(gets);
});

test("指派給 Agent：已有進行中的任務時說明並附連結，不另建立", async ({ page, request }) => {
  await request.get("/__e2e/queue?agents=reviewer");
  await login(page);
  await item(page);
  await page.route("**/api/tasks/mr", (r) => json(r, { error: "task 12 is already open for this merge request" }, 409));
  await open(page);
  await page.getByRole("button", { name: "指派給 Agent" }).click();
  const dlg = page.getByRole("dialog", { name: "指派給 Agent" });
  await dlg.getByRole("combobox", { name: "Agent" }).click();
  await page.getByRole("option", { name: "reviewer" }).click();
  await dlg.getByRole("button", { name: "指派", exact: true }).click();
  await expect(dlg.getByText("這個 MR 已有進行中的任務 #12，沒有另外建立")).toBeVisible();
  await expect(dlg.getByRole("link", { name: "查看任務 #12" })).toHaveAttribute("href", "#/tasks?id=12");
});

test("留言的結果不明時說明可能已送出，並重讀這個項目", async ({ page }) => {
  await login(page);
  const s = await item(page);
  const d = await open(page);
  await page.route("**/api/gitlab/update", (r) => json(r, { error: "oberon: POST /projects/7/merge_requests/1/notes: HTTP 502 (temporary, not retried: may have been applied)" }, 409));
  const reads = () => s.gets.filter((x) => x === "overview").length;
  const before = reads();
  s.sections.overview = () => overview({ discussions: [{ discussion_id: "d9", resolvable: false, resolved: false, notes: [note(9, "其實送出了")] }] });
  await d.getByRole("textbox", { name: "留言" }).fill("其實送出了");
  await d.getByRole("button", { name: "留言", exact: true }).click();
  await expect(page.locator("#toasts").getByRole("alert")).toContainText("操作可能已生效");
  await expect.poll(reads).toBeGreaterThan(before);
  await expect(d.locator(".gl-note, .gl-disc").getByText("其實送出了").first()).toBeVisible();
});

test("GitLab 還在檢查能不能 merge：自動重讀，結果出來後可以 Merge", async ({ page }) => {
  await login(page);
  const s = await item(page);
  let status = "checking";
  s.sections.overview = () => overview({ detailed_merge_status: status });
  const d = await open(page);
  const merge = d.getByRole("button", { name: /^Merge/ });
  await expect(merge).toBeDisabled();
  await expect(d.getByText("GitLab 檢查中")).toBeVisible();
  status = "mergeable";
  await expect(merge).toBeEnabled({ timeout: 9000 });
});

test("Merge 前列出開這個 MR 的對話還沒回答的待確認，仍可 Merge", async ({ page, request }) => {
  const { main } = (await (await request.get("/__e2e/confirmations")).json()) as { main: string };
  await login(page);
  const s = await item(page);
  s.sections.overview = () => overview({ detailed_merge_status: "mergeable" });
  // 讀不到時說明，不當成沒有
  s.sections.uran = () => undefined;
  let d = await open(page);
  await expect(d.locator(".gl-merge").getByText("還沒讀到待確認")).toBeVisible();
  s.sections.uran = () => ({ tasks: [], approvals: [], chats: [main] });
  await page.reload();
  d = await open(page);
  await expect(d.locator(".gl-merge").getByText("還有 4 筆待確認")).toBeVisible();
  // Esc 只關閉待確認，旁邊的 MR 留著
  await d.getByRole("button", { name: "先看待確認" }).click();
  await expect(page.locator("#cf-31")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.locator("#cf-panel")).toHaveCount(0);
  await expect(d).toBeVisible();
  await d.getByRole("button", { name: /^Merge/ }).click();
  const dlg = page.getByRole("dialog", { name: "Merge" });
  await expect(dlg.getByText("4 筆還沒回答或修改還沒送到：閒置多久要重新登入？")).toBeVisible();
  await expect(dlg.getByRole("button", { name: "Merge" })).toBeEnabled();
  await request.get("/__e2e/reset");
});

test("由 Issue 建立分支與 MR：完成後附 MR 的連結", async ({ page }) => {
  await login(page);
  const s = await item(page);
  s.sections.overview = () => overview({ kind: "issue", discussions: [] });
  const d = await open(page, "issue");
  await page.route("**/api/gitlab/update", (r) => json(r, { ok: true, iid: 45, web_url: "https://gitlab.example.com/group/app/-/merge_requests/45" }));
  await d.getByRole("button", { name: "建立分支與 MR" }).click();
  const dlg = page.getByRole("dialog", { name: /建立分支/ });
  await dlg.getByRole("button", { name: /^建立/ }).click();
  await expect(page.getByText("已建立分支與 MR !45")).toBeVisible();
  await expect(page.getByRole("link", { name: "查看 !45" })).toHaveAttribute("href", /item=7(!|%21)45/);
});

test("變更：GitLab 沒有提供 diff 的檔案說明原因並附連結", async ({ page }) => {
  await login(page);
  const s = await item(page);
  const file = (name: string, over: object) => ({ old_path: name, new_path: name, new_file: false, deleted_file: false, renamed_file: false, diff: "", collapsed: false, truncated: false, ...over });
  s.sections.changes = () => ({ items: [file("big.json", { collapsed: true }), file("logo.png", {})], next_page: null });
  const d = await open(page);
  await d.getByRole("tab", { name: "變更" }).click();
  await d.getByText("big.json").click();
  await expect(d.getByText("內容過大，GitLab 沒有提供")).toBeVisible();
  await expect(d.getByRole("link", { name: "在 GitLab 看 ↗" }).first()).toHaveAttribute("href", "https://gitlab.example.com/group/app/-/merge_requests/1/diffs");
});

test("描述過長被截斷時仍可只改標題", async ({ page }) => {
  await login(page);
  const s = await item(page);
  s.sections.overview = () => overview({ description_truncated: true });
  const d = await open(page);
  await d.getByRole("button", { name: "編輯標題與描述" }).click();
  const dlg = page.getByRole("dialog", { name: "編輯標題與描述" });
  await expect(dlg.getByLabel("描述")).toHaveAttribute("readonly", "");
  await dlg.getByLabel("標題").fill("新的標題");
  await dlg.getByRole("button", { name: "儲存" }).click();
  await expect(dlg).toHaveCount(0);
  expect(s.updates[0]).toMatchObject({ action: "edit", title: "新的標題" });
  expect(s.updates[0]).not.toHaveProperty("description");
});

test("清單：整頁在範圍外時說明，下一頁照伺服器給的頁碼，上一頁回到走過的頁", async ({ page }) => {
  await login(page);
  const pages: string[] = [];
  await page.route(/\/api\/gitlab\/list\?/, (r) => {
    const p = new URL(r.request().url()).searchParams.get("page") || "1";
    pages.push(p);
    return json(r, p === "1" ? { items: [], page: 1, next_page: 6 } : { items: [row(2)], page: Number(p), next_page: null });
  });
  await page.goto("/#/gitlab?kind=mr");
  await expect(page.getByText("這頁沒有範圍內的項目，下一頁可能有")).toBeVisible();
  await page.getByRole("button", { name: "下一頁" }).click();
  await expect(page.getByText("項目 2")).toBeVisible();
  await expect(page.getByText("第 2 頁")).toBeVisible();
  expect(pages.at(-1)).toBe("6");
  await page.getByRole("button", { name: "上一頁" }).click();
  await expect(page.getByText("這頁沒有範圍內的項目，下一頁可能有")).toBeVisible();
  await expect(page.getByText("第 1 頁")).toBeVisible();
});

test("卡片：點專案、label、作者可篩選；專案篩選顯示名稱", async ({ page }) => {
  await login(page);
  await page.addInitScript(() => localStorage.setItem("uran.gitlab.view", "cards"));
  const last = { q: new URLSearchParams() };
  await page.route(/\/api\/gitlab\/list\?/, (r) => {
    last.q = new URL(r.request().url()).searchParams;
    return json(r, { items: [row(1, { labels: ["bug"] })], page: 1, next_page: null });
  });
  await page.goto("/#/gitlab?kind=mr");
  await page.reload();
  const card = page.locator(".gl-cards article").first();
  await card.getByRole("button", { name: "bug" }).click();
  await expect.poll(() => last.q.get("labels")).toBe("bug");
  await card.getByRole("button", { name: "alice" }).click();
  await expect.poll(() => last.q.get("author")).toBe("alice");
  await card.getByRole("button", { name: "group/app" }).click();
  await expect.poll(() => last.q.get("project")).toBe("7");
  await expect(page.getByRole("button", { name: /專案 group\/app/ })).toBeVisible();
});

test("總覽的 widget：任務與項目狀態以中文顯示", async ({ page }) => {
  await login(page);
  const s = await item(page);
  s.watched = [{ kind: "mr", project_id: 7, path: "group/app", iid: 1, title: "修正登入", web_url: "", added_ms: 1, state: { state: "merged" }, news: null, news_ms: null, task: { id: 12, status: "claimed" } }];
  await page.route(/\/api\/gitlab\/mine/, (r) => json(r, { items: [row(2, { task: { id: 13, status: "queued" } })] }));
  await page.route("**/api/stream", (r) => r.abort());
  await page.goto("/#/overview");
  await page.reload();
  await expect(page.getByRole("link", { name: /#12 處理中/ })).toBeVisible();
  await expect(page.getByRole("link", { name: /#13 佇列中/ })).toBeVisible();
  await expect(page.locator("main").getByText("claimed", { exact: true })).toHaveCount(0);
});

test("排隊中的任務已指派：開始時固定為那個 Agent", async ({ page }) => {
  await login(page);
  await page.route("**/api/stream", (r) => r.abort());
  await page.route(/\/api\/tasks\?/, (r) => json(r, [{ id: 90, title: "已指派的任務", body: "", status: "queued", source: "user", agent: null, assignee: "reviewer", untrusted: false, created: AT, updated: AT }]));
  await page.goto("/#/tasks?id=90");
  const blade = page.locator(".blade");
  await expect(blade.getByText("指派給 reviewer")).toBeVisible();
  await blade.getByRole("button", { name: "立即開始" }).click();
  const dlg = page.getByRole("dialog");
  await expect(dlg).toContainText("reviewer");
  await expect(dlg.getByRole("combobox", { name: "Agent" })).toHaveCount(0);
});

test("更新 uran 後重新載入：只勾選的 internal note 還在；批次的勾選先問", async ({ page }) => {
  await login(page);
  await item(page);
  await page.route("**/api/gitlab/list?*", (r) => json(r, { items: [row(1)], page: 1, next_page: null }));
  const d = await open(page);
  const internal = d.getByRole("checkbox", { name: "internal note" });
  const stale = page.locator(".stale-bar:visible");
  await internal.check();
  await page.request.get("/__e2e/build?id=fedcba9876543210");
  try {
    // GitLab 的回應是攔截的，沒有 build id：由別頁的請求發現
    await page.goto("/#/system");
    await expect(stale).toBeVisible();
    await page.goto("/#/gitlab?kind=mr");
    await page.getByRole("checkbox", { name: "選取 group/app!1" }).check();
    await stale.getByRole("button", { name: "重新載入" }).click();
    const ask = page.getByRole("dialog", { name: "重新載入" });
    await expect(ask).toContainText("放棄 1 項未儲存的變更");
    await ask.getByRole("button", { name: "仍要重新載入" }).click();
    await expect(stale).toHaveCount(0);
    await open(page);
    await expect(internal).toBeChecked();
  } finally {
    await page.request.get("/__e2e/reset");
  }
});

test("更新 uran 後重新載入：留言停在「內容像金鑰」時先問", async ({ page }) => {
  await login(page);
  await item(page);
  await page.route("**/api/gitlab/update", (r) => json(r, { error: "the text looks like it contains a key; confirm to send it anyway", key_warning: { confirm: "2".repeat(64), hits: [{ field: "body", line: 1, kind: "glpat-" }], total: 1 } }, 409));
  await page.request.get("/__e2e/build?id=fedcba9876543210");
  try {
    await page.goto("/#/system");
    const stale = page.locator(".stale-bar:visible");
    await expect(stale).toBeVisible();
    const d = await open(page);
    // uran 回應得慢：等待時送出留言
    const g = gate();
    await page.route("**/api/session", async (r) => {
      await g.p;
      await r.continue();
    });
    await stale.getByRole("button", { name: "重新載入" }).click();
    await d.locator("textarea").last().fill("像金鑰的內容");
    await d.getByRole("button", { name: "留言", exact: true }).click();
    const warning = page.getByRole("dialog", { name: "內容像金鑰" });
    await expect(warning).toBeVisible();
    g.done();
    const ask = page.getByRole("dialog", { name: "重新載入" });
    await expect(ask).toContainText("放棄 1 項未儲存的變更");
    await ask.getByRole("button", { name: "取消" }).click();
    await warning.getByRole("button", { name: "取消" }).click();
    await expect(d.locator("textarea").last()).toHaveValue("像金鑰的內容");
  } finally {
    await page.request.get("/__e2e/reset");
  }
});

test("留言：internal note 的勾選與草稿一起保留；送出失敗也還原，成功後清除", async ({ page }) => {
  await login(page);
  const s = await item(page);
  const d = await open(page);
  const internal = d.getByRole("checkbox", { name: "internal note" });
  await d.locator("textarea").last().fill("內部討論");
  await internal.check();
  // 換頁再回來
  await page.goto("/#/tasks");
  await expect(d).toHaveCount(0);
  await open(page);
  await expect(d.locator("textarea").last()).toHaveValue("內部討論");
  await expect(internal).toBeChecked();
  // 送出失敗；等待期間取消勾選、又打了字，還原的文字仍是 internal
  const g = gate();
  await page.route("**/api/gitlab/update", async (r) => {
    await g.p;
    return json(r, { error: "oberon is not connected" }, 409);
  });
  await d.getByRole("button", { name: "留言", exact: true }).click();
  await internal.uncheck();
  await d.locator("textarea").last().fill("再一句");
  g.done();
  await expect(d.locator("textarea").last()).toHaveValue("內部討論\n再一句");
  await expect(internal).toBeChecked();
  await page.unroute("**/api/gitlab/update");
  await page.route("**/api/gitlab/update", (r) => {
    s.updates.push(r.request().postDataJSON() as Record<string, unknown>);
    return json(r, {});
  });
  await d.getByRole("button", { name: "留言", exact: true }).click();
  await expect(d.locator("textarea").last()).toHaveValue("");
  await expect(internal).not.toBeChecked();
  expect(s.updates).toMatchObject([{ action: "comment", internal: true }]);
});

test("詳細：重讀到新的狀態時再記下已開啟，內容沒變時不重送", async ({ page }) => {
  await login(page);
  const s = await item(page);
  let seen = 0;
  await page.route("**/api/gitlab/seen", (r) => {
    seen += 1;
    return json(r, {});
  });
  const d = await open(page);
  await expect.poll(() => seen).toBe(1);
  const reload = d.getByRole("button", { name: "重新整理" });
  const reads = s.gets.filter((x) => x === "overview").length;
  await reload.click();
  await expect.poll(() => s.gets.filter((x) => x === "overview").length).toBe(reads + 1);
  s.sections.overview = () => overview({ user_notes_count: 3 });
  await reload.click();
  await expect.poll(() => seen).toBe(2);
});

test("更多篩選：輸入後套用到清單，套用中的可逐一移除，不合格的值留在對話框", async ({ page }) => {
  const urls: string[] = [];
  await page.route("**/api/gitlab/list?*", (r) => {
    urls.push(r.request().url());
    return json(r, { items: [row(1)], page: 1, next_page: null });
  });
  await login(page);
  await page.goto("/#/gitlab");
  await page.getByRole("button", { name: "更多篩選" }).click();
  const dialog = page.getByRole("dialog", { name: "更多篩選" });
  await dialog.getByLabel("Reviewer", { exact: true }).fill("a b");
  await dialog.getByRole("button", { name: "套用" }).click();
  await expect(dialog.getByRole("alert")).toContainText("帳號名稱");
  await dialog.getByLabel("Reviewer", { exact: true }).fill("@carol");
  await dialog.getByLabel("Milestone", { exact: true }).fill("v1.0");
  await dialog.getByLabel("Label", { exact: true }).fill("bug, ui");
  await dialog.getByRole("button", { name: "套用" }).click();
  await expect(dialog).toHaveCount(0);
  const last = () => new URL(urls.at(-1)!).searchParams;
  await expect.poll(() => [last().get("reviewer"), last().get("milestone"), last().get("labels")]).toEqual(["carol", "v1.0", "bug,ui"]);
  await page.getByRole("button", { name: "Reviewer @carol" }).click();
  await expect.poll(() => last().get("reviewer")).toBe("");
  expect(last().get("milestone")).toBe("v1.0");
});

test("Milestone：從清單選、可搜尋與移除；清單讀不到時仍能移除，不影響其他欄位", async ({ page }) => {
  await login(page);
  const s = await item(page);
  // 目前的 milestone 已關閉：不在清單上，仍列出
  s.sections.overview = () => overview({ milestone: { id: 400, title: "v0.9" } });
  const d = await open(page);
  const edit = (label: string) => d.locator(".gl-attr").filter({ hasText: label }).getByRole("button", { name: "編輯" }).click();
  await edit("Milestone");
  const dialog = page.getByRole("dialog", { name: "Milestone" });
  await expect(dialog.getByRole("radio", { name: /v0\.9/ })).toBeChecked();
  await expect(dialog.getByRole("radio")).toHaveCount(5);
  await wide(dialog);
  await expect(dialog.getByRole("button", { name: "儲存" })).toBeDisabled();
  await dialog.getByRole("radio", { name: /2027 Q1/ }).check();
  // 換搜尋字後選到的仍在
  await dialog.getByRole("searchbox").fill("v2");
  await expect(dialog.getByRole("radio", { name: /v1\.0/ })).toHaveCount(0);
  await expect(dialog.getByRole("radio", { name: /2027 Q1/ })).toBeChecked();
  await dialog.getByRole("button", { name: "儲存" }).click();
  await expect(dialog).toHaveCount(0);
  expect(s.updates).toEqual([{ kind: "mr", project: 7, iid: 1, action: "milestone", milestone_id: 601 }]);
  await page.route("**/api/gitlab/milestones?*", (r) => json(r, { error: "oberon is not connected" }, 502));
  await edit("Milestone");
  await expect(dialog.getByRole("button", { name: "重試" })).toBeVisible();
  await dialog.getByRole("radio", { name: "無", exact: true }).check();
  await dialog.getByRole("button", { name: "儲存" }).click();
  await expect(dialog).toHaveCount(0);
  expect(s.updates.at(-1)).toMatchObject({ action: "milestone", milestone_id: null });
});

test("更多篩選：按上一頁由 MR 回到 Issue 時清掉只有 MR 有的篩選", async ({ page }) => {
  const bad: string[] = [];
  let last = "";
  await page.route("**/api/gitlab/list?*", (r) => {
    const p = new URL(r.request().url()).searchParams;
    last = p.get("kind")!;
    if (p.get("kind") === "issue" && (p.get("reviewer") !== "" || p.get("draft") !== "" || p.get("target") !== "")) bad.push(r.request().url());
    return json(r, { items: [row(1)], page: 1, next_page: null });
  });
  await login(page);
  await page.goto("/#/gitlab?kind=issue");
  await expect.poll(() => last).toBe("issue");
  await page.getByRole("combobox", { name: "類型" }).click();
  await page.getByRole("option", { name: /MR|Merge/ }).click();
  await expect.poll(() => last).toBe("mr");
  await page.getByRole("button", { name: "更多篩選" }).click();
  const dialog = page.getByRole("dialog", { name: "更多篩選" });
  await dialog.getByLabel("Reviewer", { exact: true }).fill("carol");
  await dialog.getByRole("button", { name: "套用" }).click();
  await expect(page.getByRole("button", { name: "Reviewer @carol" })).toBeVisible();
  await page.goBack();
  await expect.poll(() => last).toBe("issue");
  await expect(page.getByRole("button", { name: "Reviewer @carol" })).toHaveCount(0);
  expect(bad).toEqual([]);
});

test("更多篩選：Milestone 列出各專案的標題，沒列出的也能輸入", async ({ page }) => {
  const asked: string[] = [];
  const urls: string[] = [];
  await page.route("**/api/gitlab/list?*", (r) => {
    urls.push(r.request().url());
    return json(r, { items: [row(1), row(2, { project_id: 8, path: "group/web" })], page: 1, next_page: null });
  });
  await page.route("**/api/gitlab/milestones?*", (r) => {
    const project = new URL(r.request().url()).searchParams.get("project")!;
    asked.push(project);
    // 一個專案讀不到：其他專案的照列
    return project === "8" ? json(r, { error: "x" }, 502) : json(r, { items: [{ id: 501, title: "v1.0", group: false }], more: false, project_id: 7, path: "group/app" });
  });
  await login(page);
  await page.goto("/#/gitlab");
  await expect(page.getByText("group/web").first()).toBeAttached();
  await page.getByRole("button", { name: "更多篩選" }).click();
  const dialog = page.getByRole("dialog", { name: "更多篩選" });
  await expect(dialog.locator("datalist option")).toHaveCount(2);
  expect(await dialog.locator("datalist option").evaluateAll((os) => os.map((o) => (o as HTMLOptionElement).value))).toEqual(["None", "v1.0"]);
  expect([...new Set(asked)].sort()).toEqual(["7", "8"]);
  await dialog.getByLabel("Milestone", { exact: true }).fill("closed one");
  await dialog.getByRole("button", { name: "套用" }).click();
  await expect.poll(() => new URL(urls.at(-1)!).searchParams.get("milestone")).toBe("closed one");
});
