// GitLab 頁 (docs/web/gitlab.md) 的純函式：網址的參數、API 路徑、新動態與狀態的文字、scoped label、
// GitLab 內容中的連結與參照 (`!123`、`#45`、`group/project!12`、`@user`)。

import type { GitLabKind, GitLabMilestonesView, GitLabRow, GitLabNews, GitLabOverview } from "../api/types";
import type { Check } from "./validate";

export type ListState = "opened" | "merged" | "closed" | "all";
export type Section = "overview" | "commits" | "pipelines" | "changes" | "uran" | "labels";
/** 詳細中概要以外的分頁 */
export type Tab = "commits" | "pipelines" | "changes" | "uran";
export type MineTab = "review" | "mine" | "assigned" | "mention";

export interface ItemRef {
  kind: GitLabKind;
  project: number;
  iid: number;
}

/** GitLab 頁的選擇 (寫進網址) */
export interface GitLabQuery {
  kind: GitLabKind;
  state: ListState;
  /** 專案 id (null：全部) */
  project: number | null;
  q: string;
  item: ItemRef | null;
  /** 詳細的分頁 (省略為概要；要有 item) */
  tab?: Tab;
}

export const GITLAB_QUERY: GitLabQuery = { kind: "mr", state: "opened", project: null, q: "", item: null };

/** 各類項目在概要之外的分頁 */
export const TABS: Record<GitLabKind, readonly Tab[]> = { mr: ["commits", "pipelines", "changes", "uran"], issue: ["uran"] };

/** 搜尋字的上限 (字元；同 proto 的 Search) */
export const MAX_SEARCH = 100;
/** 1 到 2^53−1 的十進位 (無前導 0) */
const ID_RE = /^[1-9][0-9]{0,15}$/;

export function parseId(s: string): number | null {
  if (!ID_RE.test(s)) return null;
  const n = Number(s);
  return Number.isSafeInteger(n) ? n : null;
}

/** `<project>!<iid>` (MR) 或 `<project>#<iid>` (Issue；網址中為 `%23`) */
function parseItem(v: string, kind: GitLabKind): ItemRef | null {
  const m = /^([0-9]+)([!#])([0-9]+)$/.exec(v);
  if (!m) return null;
  if ((m[2] === "!") !== (kind === "mr")) return null;
  const project = parseId(m[1]!);
  const iid = parseId(m[3]!);
  return project !== null && iid !== null ? { kind, project, iid } : null;
}

/** `?kind=&state=&project=&q=&item=&tab=`：只認這些鍵、各一次；任何一個不合格就整個忽略 */
export function gitlabQuery(search: string): GitLabQuery {
  const out: GitLabQuery = { ...GITLAB_QUERY };
  if (search === "") return out;
  const seen = new Map<string, string>();
  for (const part of search.split("&")) {
    const m = /^(kind|state|project|q|item|tab)=([^&=]*)$/.exec(part);
    if (!m || seen.has(m[1]!)) return { ...GITLAB_QUERY };
    let v: string;
    try {
      v = decodeURIComponent(m[2]!);
    } catch {
      return { ...GITLAB_QUERY };
    }
    seen.set(m[1]!, v);
  }
  const kind = seen.get("kind") ?? "mr";
  if (kind !== "mr" && kind !== "issue") return { ...GITLAB_QUERY };
  out.kind = kind;
  const state = seen.get("state");
  if (state !== undefined) {
    if (!(state === "opened" || state === "closed" || state === "all" || (state === "merged" && kind === "mr"))) return { ...GITLAB_QUERY };
    out.state = state;
  }
  const project = seen.get("project");
  if (project !== undefined) {
    const p = parseId(project);
    if (p === null) return { ...GITLAB_QUERY };
    out.project = p;
  }
  const q = seen.get("q");
  if (q !== undefined) {
    if (q === "" || Array.from(q).length > MAX_SEARCH) return { ...GITLAB_QUERY };
    out.q = q;
  }
  const item = seen.get("item");
  if (item !== undefined) {
    const it = parseItem(item, kind);
    if (it === null) return { ...GITLAB_QUERY };
    out.item = it;
  }
  const tab = seen.get("tab");
  if (tab !== undefined) {
    const t = TABS[kind].find((x) => x === tab);
    if (!t || out.item === null) return { ...GITLAB_QUERY };
    out.tab = t;
  }
  return out;
}

/** 網址的查詢字串 (預設值不寫) */
export function gitlabSearch(q: GitLabQuery): string {
  const parts: string[] = [];
  if (q.kind !== "mr") parts.push(`kind=${q.kind}`);
  if (q.state !== "opened") parts.push(`state=${q.state}`);
  if (q.project !== null) parts.push(`project=${q.project}`);
  if (q.q !== "") parts.push(`q=${encodeURIComponent(q.q)}`);
  if (q.item !== null) parts.push(`item=${q.item.project}${q.item.kind === "mr" ? "!" : "%23"}${q.item.iid}`);
  if (q.item !== null && q.tab) parts.push(`tab=${q.tab}`);
  return parts.join("&");
}

/** 清單的排序與「最近更新」(同 proto 的 ListSort、UpdatedWithin) */
export type ListSort = "updated_desc" | "updated_asc" | "created_desc" | "created_asc";
export type UpdatedWithin = "" | "1d" | "7d" | "30d" | "90d";

/** 清單其他的篩選 (不寫進網址；空字串為不篩選) */
export interface ListFilters {
  labels: readonly string[];
  author: string;
  assignee: string;
  milestone: string;
  updated: UpdatedWithin;
  sort: ListSort;
  /** 以下只有 MR 有 */
  reviewer: string;
  draft: "" | "true" | "false";
  target: string;
}

export const LIST_FILTERS: ListFilters = { labels: [], author: "", assignee: "", milestone: "", updated: "", sort: "updated_desc", reviewer: "", draft: "", target: "" };

/** 換類型：清掉 label 與只有 MR 有的 */
export const forKind = (f: ListFilters): ListFilters => ({ ...f, labels: [], reviewer: "", draft: "", target: "" });

/** 列表篩選的 label 上限 (同 proto 的 1..=10) */
export const MAX_FILTER_LABELS = 10;

/** 以文字輸入的篩選 (「更多篩選」)：整理 (去掉前後空白與帳號的 `@`)、檢查；規則同 proto。
 * `current` 為套用中的 label：名稱含全形逗號的不拆開 */
export type FilterText = Pick<ListFilters, "author" | "assignee" | "reviewer" | "milestone" | "target"> & { labels: string };
export function parseFilters(t: FilterText, current: readonly string[] = []): { value: Omit<ListFilters, "updated" | "sort" | "draft">; errors: Partial<Record<keyof FilterText, string>> } {
  const errors: Partial<Record<keyof FilterText, string>> = {};
  const user = (k: "author" | "assignee" | "reviewer") => {
    const v = t[k].trim().replace(/^@/, "");
    if (v !== "" && !/^[A-Za-z0-9_.-]{1,255}$/.test(v)) errors[k] = "請輸入 GitLab 的帳號名稱 (英數與 . _ -)";
    return v;
  };
  const milestone = t.milestone.trim();
  if (Array.from(milestone).length > MAX_SEARCH) errors.milestone = `最多 ${MAX_SEARCH} 個字元`;
  const target = t.target.trim();
  if (target !== "") {
    const bad = branchError(target);
    if (bad) errors.target = bad;
  }
  const labels = [...new Set(t.labels.split(",").flatMap((l) => (current.includes(l.trim()) ? [l] : l.split("，"))).map((l) => l.trim()).filter((l) => l !== ""))];
  if (labels.length > MAX_FILTER_LABELS) errors.labels = `最多 ${MAX_FILTER_LABELS} 個`;
  else if (labels.some((l) => Array.from(l).length > 255)) errors.labels = "每個最多 255 個字元";
  return { value: { labels, author: user("author"), assignee: user("assignee"), reviewer: user("reviewer"), milestone, target }, errors };
}

/** `GET /api/gitlab/list` (查詢參數全部都要有，選填的空著) */
export function listPath(q: GitLabQuery, page: number, f: ListFilters = LIST_FILTERS): string {
  const p = new URLSearchParams();
  p.set("kind", q.kind);
  p.set("state", q.state);
  p.set("project", q.project === null ? "" : String(q.project));
  p.set("q", q.q);
  p.set("labels", f.labels.join(","));
  p.set("author", f.author);
  p.set("assignee", f.assignee);
  p.set("reviewer", f.reviewer);
  p.set("milestone", f.milestone);
  p.set("draft", f.draft);
  p.set("target", f.target);
  p.set("updated", f.updated);
  p.set("sort", f.sort);
  p.set("page", page > 1 ? String(page) : "");
  return `/api/gitlab/list?${p.toString().replace(/\+/g, "%20")}`;
}

export function itemPath(r: ItemRef, section: Section, page = 1, q = ""): string {
  const p = new URLSearchParams();
  p.set("kind", r.kind);
  p.set("project", String(r.project));
  p.set("iid", String(r.iid));
  p.set("section", section);
  p.set("page", page > 1 ? String(page) : "");
  p.set("q", q);
  return `/api/gitlab/item?${p.toString().replace(/\+/g, "%20")}`;
}

export const milestonesPath = (project: number, q = "") => `/api/gitlab/milestones?project=${project}&q=${encodeURIComponent(q)}`;

/** 沒有篩選專案時，最多讀幾個專案的 milestone (每個專案一次請求) */
const MAX_MILESTONE_PROJECTS = 5;
/** 讀哪些專案的 milestone：目前列表上最先出現的；列表是空的時用之前看過的 */
export const milestoneProjects = (rows: readonly Pick<GitLabRow, "project_id">[], seen: Iterable<number>): number[] => [...new Set(rows.length > 0 ? rows.map((r) => r.project_id) : seen)].slice(0, MAX_MILESTONE_PROJECTS);

/** 篩選可選的 milestone 標題：各專案的合併，同名的只列一次 (篩選依標題)；太長而不能篩選的不列 */
export function milestoneTitles(views: readonly GitLabMilestonesView[]): { title: string; note: string }[] {
  const out = new Map<string, string>();
  for (const v of views)
    for (const m of v.items) if (!out.has(m.title) && Array.from(m.title).length <= MAX_SEARCH) out.set(m.title, m.group ? "群組" : v.path);
  return [...out].map(([title, note]) => ({ title, note }));
}

export const minePath = (tab: MineTab) => `/api/gitlab/mine?tab=${tab}`;
export const WATCH_PATH = "/api/gitlab/watch";

/** 畫面上的編號：`group/project!12`、`group/project#3` */
export function refText(kind: GitLabKind, path: string, iid: number): string {
  return `${path}${kind === "mr" ? "!" : "#"}${iid}`;
}

export const sameItem = (a: ItemRef | null, b: ItemRef | null) => a !== null && b !== null && a.kind === b.kind && a.project === b.project && a.iid === b.iid;

const PIPELINE_TEXT: Record<string, string> = {
  success: "成功",
  failed: "失敗",
  running: "執行中",
  pending: "等待中",
  canceled: "已取消",
  skipped: "略過",
  manual: "待手動",
  created: "已建立",
  waiting_for_resource: "等待資源",
  preparing: "準備中",
  scheduled: "已排程",
  canceling: "取消中",
};

export const pipelineText = (s: string) => PIPELINE_TEXT[s] ?? s;

const STATE_TEXT: Record<string, string> = { opened: "Open", merged: "Merged", closed: "Closed", locked: "Locked" };
export const stateText = (s: string) => STATE_TEXT[s] ?? s;

/** 新動態的文字 (沒有時為空字串)：例如「2 則新留言、新的 push、pipeline 失敗」 */
export function newsText(n: GitLabNews | null | undefined): string {
  if (!n) return "";
  const out: string[] = [];
  if (n.notes !== undefined && n.notes > 0) out.push(`${n.notes} 則新留言`);
  if (n.push === true) out.push("新的 push");
  if (n.pipeline !== undefined) out.push(`pipeline ${pipelineText(n.pipeline)}`);
  if (n.state !== undefined) out.push(n.state === "merged" ? "已 merge" : n.state === "closed" ? "已關閉" : n.state === "opened" ? "重新開啟" : n.state);
  return out.join("、");
}

/** scoped label (`key::value`)：最後一個 `::` 之前為 scope */
export function scopedLabel(name: string): { scope: string; value: string } | null {
  const i = name.lastIndexOf("::");
  if (i <= 0 || i + 2 >= name.length) return null;
  return { scope: name.slice(0, i), value: name.slice(i + 2) };
}

/** 項目的網址 (`<gitlab.url>/<path>/-/merge_requests/<iid>`) → GitLab 的網址 (`gitlab.url`)；不合時 null */
export function gitlabBase(webUrl: string, path: string): string | null {
  const marker = `/${path}/-/`;
  const i = webUrl.indexOf(marker);
  if (i <= 0) return null;
  let u: URL;
  try {
    u = new URL(webUrl.slice(0, i));
  } catch {
    return null;
  }
  if ((u.protocol !== "https:" && u.protocol !== "http:") || u.username !== "" || u.password !== "") return null;
  return u.href.replace(/\/$/, "");
}

/** GitLab 內容中的連結 → 可開啟的網址：`https:`，或在 `gitlab.url` 之下 (含 `http:` 的 gitlab.url)；
 * 相對路徑：`/` 開頭為 gitlab.url 之下，`uploads/` 為專案之下，其他為 repo 預設分支的檔案 (`-/blob/HEAD/`)。其他 (javascript:、data:、帳密等) 為 null */
export function gitlabHref(href: string | null | undefined, base: string | null, projectPath: string | null): string | null {
  if (!href) return null;
  let u: URL;
  try {
    if (/^[a-z][a-z0-9+.-]*:/i.test(href)) u = new URL(href);
    else if (base === null) return null;
    else if (href.startsWith("//")) return null;
    else if (href.startsWith("/")) u = new URL(base + href);
    else if (projectPath === null || href.startsWith("#") || href.startsWith("?")) return null;
    // 附件在專案之下；其他相對路徑是 repo 的檔案 (預設分支)
    else u = new URL(href, isUpload(href) ? `${base}/${projectPath}/` : `${base}/${projectPath}/-/blob/HEAD/`);
  } catch {
    return null;
  }
  if (u.username !== "" || u.password !== "") return null;
  if (u.protocol === "https:") return u.href;
  if (u.protocol === "http:" && base !== null && base.startsWith("http:") && (u.href === base || u.href.startsWith(base + "/"))) return u.href;
  return null;
}

/** 附件 (`/uploads/…`)：不在 uran 載入，改成「在 GitLab 看」 */
export function isUpload(href: string): boolean {
  return /^(?:\/[^?#]*)?\/uploads\//.test(href) || href.startsWith("uploads/");
}

export type Segment = string | { text: string; href: string };

/**
 * GitLab 的參照：`group/project!12`、`group/project#3`、`!12`、`#3`、`@user`。
 * 前後只看英數與網址、路徑會用到的符號，中文與標點都可以緊接：`看g/p!12的修改`、`「g/p!12」`。
 * 後面的 `.`、`-`、`/` 接著英數時是別的東西 (`#3.5`、`#3-setup`、`@types/node`)；
 * `:` 前面是主機時，路徑是網址或 SSH 的一部分 (`localhost:5173/a#3`、`git@host:g/p#3`)
 */
const REF_RE = /(?<![\w./~@&=?%$+\\!#-])(?:((?<![@./][\w.-]{0,253}:)(?!(?<=:)\d+\/)\w[\w.-]*(?:\/(?!\.{1,2}[/!#]|-)[\w.-]+)+)?([!#])([1-9][0-9]{0,9})(?![\w]|[./-]\w)|@(\w(?:[\w.-]{0,253}[\w-])?)(?![\w/@]|[.-]\w))/g;
/** 文件的段落 (`docs/a.md#3-setup`)，不是 Issue */
const DOC = /\.(?:md|mdx|html?)$/i;

/** 文字中的參照換成連結 (沒有 gitlab.url 時不換；`mentions` 為 false 時不換 `@user`) */
export function linkRefs(text: string, base: string | null, projectPath: string | null, mentions = true): Segment[] {
  if (base === null) return [text];
  const out: Segment[] = [];
  let last = 0;
  for (const m of text.matchAll(REF_RE)) {
    const start = m.index;
    const whole = m[0];
    const [, own, mark, iid, user] = m;
    let href: string | null = null;
    if (user !== undefined) {
      if (mentions) href = `${base}/${user}`;
    } else {
      const path = own ?? projectPath;
      if (path !== null && !(mark === "#" && DOC.test(path))) href = `${base}/${path}/-/${mark === "!" ? "merge_requests" : "issues"}/${iid}`;
    }
    if (href === null) continue;
    if (start > last) out.push(text.slice(last, start));
    out.push({ text: whole, href });
    last = start + whole.length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

/** merge 區塊：能不能 merge 與原因 */
export function mergeBlock(o: GitLabOverview): { ok: boolean; reason: string } {
  if (o.state !== "opened") return { ok: false, reason: o.state === "merged" ? "已 merge" : "已關閉" };
  if (o.draft) return { ok: false, reason: "Draft：先標為 Ready" };
  if (o.has_conflicts) return { ok: false, reason: "有衝突" };
  const status = o.detailed_merge_status ?? "";
  if (status === "mergeable") return { ok: true, reason: "可以 merge" };
  const why: Record<string, string> = {
    ci_must_pass: "pipeline 要先成功",
    ci_still_running: "pipeline 執行中",
    discussions_not_resolved: "有未解決的討論",
    not_approved: "需要核准",
    blocked_status: "被其他 MR 擋住",
    draft_status: "Draft：先標為 Ready",
    conflict: "有衝突",
    need_rebase: "需要 rebase",
    checking: "GitLab 檢查中",
    preparing: "GitLab 準備中",
    unchecked: "GitLab 尚未檢查",
    not_open: "不是 Open",
    jira_association_missing: "缺少 Jira 關聯",
    requested_changes: "有人要求修改",
  };
  return { ok: false, reason: why[status] ?? (status === "" ? "GitLab 沒有回報狀態" : status) };
}

/** GitLab 還在算能不能 merge (剛 push、剛標為 Ready)：過幾秒重讀 */
export const mergePending = (o: Pick<GitLabOverview, "kind" | "state" | "draft" | "detailed_merge_status">): boolean =>
  o.kind === "mr" && o.state === "opened" && !o.draft && ["checking", "unchecked", "preparing"].includes(o.detailed_merge_status ?? "");

/** 變更分頁中一個檔案沒有 diff 時的說明；有 diff 時為 null */
export function emptyDiff(c: { diff: string; collapsed?: boolean; truncated?: boolean }): string | null {
  if (c.diff !== "") return null;
  return c.collapsed || c.truncated ? "內容過大，GitLab 沒有提供" : "沒有內容差異 (例如只改檔名，或二進位檔)";
}

/** 未解決的討論數 (可解決且未解決的討論串) */
export function unresolved(o: GitLabOverview): number {
  return o.discussions.filter((d) => d.resolvable === true && d.resolved === false).length;
}

/** 要建立的分支名稱：以前綴開頭、之後至少一個字元 */
export function checkBranch(branch: string, prefix: string): Check {
  if (prefix === "" || !branch.startsWith(prefix) || branch.length <= prefix.length) return `需以 ${prefix} 開頭，後面至少一個字元`;
  return branchError(branch);
}

/** 分支名稱的格式 (同 proto 的 check_branch) */
function branchError(branch: string): Check {
  if (branch.length > 255) return "最多 255 個字元";
  if (!/^[A-Za-z0-9_./-]+$/.test(branch)) return "只能用英數與 - _ . /";
  if (/^[-/.]|[/.]$|\.lock$|\.\.|\/[/.-]/.test(branch)) return "不可有 .. 或 //，每一段不可以 - 或 . 開頭，結尾不可為 / . 或 .lock";
  return null;
}

/** Issue 建立分支的預設名稱：`<前綴><iid>-<標題的 slug>` (最多 60 字元) */
export function defaultBranch(prefix: string, iid: number, title: string): string {
  const slug = title
    .toLowerCase()
    .normalize("NFKD")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 40)
    .replace(/-+$/g, "");
  return `${prefix}${iid}${slug === "" ? "" : `-${slug}`}`;
}

/** 是 bot 的帳號 (GitLab 的使用者名稱不分大小寫；沒有設定 bot 時都不是) */
export const isBot = (author: string, bot: string | null | undefined): boolean => !!bot && author.toLowerCase() === bot.toLowerCase();

// ---------------------------------------------------------------- 批次分派

/** 清單一列的 key (選取用) */
export const rowKey = (r: { kind: string; project_id: number; iid: number }) => `${r.kind}${r.project_id}-${r.iid}`;

/** 可以分派：沒有開啟中 (等待、處理中) 的 uran 任務 */
export const canDispatch = (r: { task: { status: string } | null }) => r.task === null || !(r.task.status === "queued" || r.task.status === "claimed");

/** 一次最多分派的項目數 (proto 的 MAX_DISPATCH) */
export const MAX_DISPATCH = 50;

/** 分派的請求：類型、專案路徑、iid */
type DispatchRow = { kind: GitLabKind; project_id: number; path: string; iid: number };

/** 分派送出的專案：有專案 id 時用 id (core 以 id 確認同一個項目已有進行中的任務)，否則用路徑 */
const dispatchProject = (r: DispatchRow): string => (r.project_id > 0 ? String(r.project_id) : r.path);

export function dispatchItems(rows: readonly DispatchRow[]): { kind: GitLabKind; project: string; iid: number }[] {
  return rows.map((r) => ({ kind: r.kind, project: dispatchProject(r), iid: r.iid }));
}

/** 分派成功 (排隊或已指定) 的列：失敗的留著讓你重試，成功的不再送出 */
export function dispatchedRows<T extends DispatchRow>(rows: readonly T[], results: readonly { kind: string; project: string; iid: number; state: string }[]): T[] {
  const ok = new Set(results.filter((x) => x.state !== "failed").map((x) => `${x.kind}:${x.project}:${x.iid}`));
  return rows.filter((r) => ok.has(`${r.kind}:${dispatchProject(r)}:${r.iid}`));
}

/** 分派結果的摘要：排隊、只指定、失敗的數量 */
export function dispatchSummary(results: readonly { state: string }[]): string {
  const n = (s: string) => results.filter((r) => r.state === s).length;
  return [n("queued") > 0 ? `${n("queued")} 個排隊開始` : "", n("assigned") > 0 ? `${n("assigned")} 個已指定` : "", n("failed") > 0 ? `${n("failed")} 個失敗` : ""].filter(Boolean).join("，");
}
