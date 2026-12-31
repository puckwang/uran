import { describe, expect, it } from "vitest";
import type { GitLabOverview } from "../src/api/types";
import {
  checkBranch,
  defaultBranch,
  dispatchedRows,
  dispatchItems,
  emptyDiff,
  GITLAB_QUERY,
  gitlabBase,
  gitlabHref,
  gitlabQuery,
  gitlabSearch,
  itemPath,
  isUpload,
  isBot,
  linkRefs,
  forKind,
  LIST_FILTERS,
  listPath,
  parseFilters,
  mergeBlock,
  milestoneProjects,
  milestonesPath,
  milestoneTitles,
  mergePending,
  pipelineText,
  newsText,
  scopedLabel,
} from "../src/lib/gitlab";

describe("gitlabQuery", () => {
  it("round-trips the selection", () => {
    const q = { kind: "issue" as const, state: "closed" as const, project: 7, q: "登入 bug", item: { kind: "issue" as const, project: 7, iid: 3 } };
    expect(gitlabSearch(q)).toBe("kind=issue&state=closed&project=7&q=%E7%99%BB%E5%85%A5%20bug&item=7%233");
    expect(gitlabQuery(gitlabSearch(q))).toEqual(q);
    expect(gitlabQuery("")).toEqual(GITLAB_QUERY);
    expect(gitlabQuery("item=7!3")).toEqual({ ...GITLAB_QUERY, item: { kind: "mr", project: 7, iid: 3 } });
  });

  it("keeps the tab of the selected item only", () => {
    const mr = { ...GITLAB_QUERY, item: { kind: "mr" as const, project: 7, iid: 3 } };
    for (const tab of ["commits", "pipelines", "changes", "uran"] as const) {
      expect(gitlabSearch({ ...mr, tab })).toBe(`item=7!3&tab=${tab}`);
      expect(gitlabQuery(`item=7!3&tab=${tab}`)).toEqual({ ...mr, tab });
    }
    expect(gitlabSearch({ ...GITLAB_QUERY, tab: "changes" })).toBe("");
    expect(gitlabQuery("kind=issue&item=7%233&tab=uran").tab).toBe("uran");
  });

  it("ignores the whole query when any part is invalid", () => {
    for (const bad of [
      "tab=changes",
      "item=7!3&tab=overview",
      "item=7!3&tab=labels",
      "item=7!3&tab=",
      "item=7!3&tab=uran&tab=uran",
      "kind=issue&item=7%233&tab=changes",
      "kind=epic",
      "kind=issue&state=merged",
      "project=07",
      "project=9007199254740992",
      "item=7%233",
      "kind=issue&item=7!3",
      "q=",
      `q=${"x".repeat(101)}`,
      "state=opened&state=closed",
      "x=1",
      "q=%E0%A4%A",
      "item=7!3!4",
    ]) {
      expect(gitlabQuery(bad), bad).toEqual(GITLAB_QUERY);
    }
  });
});

describe("api paths", () => {
  it("sends every key, optional ones empty", () => {
    expect(listPath({ ...GITLAB_QUERY, q: "a b" }, 1, { ...LIST_FILTERS, labels: ["x::y", "z"] })).toBe(
      "/api/gitlab/list?kind=mr&state=opened&project=&q=a%20b&labels=x%3A%3Ay%2Cz&author=&assignee=&reviewer=&milestone=&draft=&target=&updated=&sort=updated_desc&page=",
    );
    expect(listPath(GITLAB_QUERY, 2, { ...LIST_FILTERS, assignee: "bob", reviewer: "carol", milestone: "v1 & v2", draft: "false", target: "release/1", updated: "7d", sort: "created_asc" })).toBe(
      "/api/gitlab/list?kind=mr&state=opened&project=&q=&labels=&author=&assignee=bob&reviewer=carol&milestone=v1%20%26%20v2&draft=false&target=release%2F1&updated=7d&sort=created_asc&page=2",
    );
    expect(itemPath({ kind: "mr", project: 1, iid: 2 }, "labels", 1, "ui")).toBe("/api/gitlab/item?kind=mr&project=1&iid=2&section=labels&page=&q=ui");
    expect(itemPath({ kind: "issue", project: 1, iid: 2 }, "overview", 3)).toBe("/api/gitlab/item?kind=issue&project=1&iid=2&section=overview&page=3&q=");
  });
});

describe("更多篩選", () => {
  it("milestone 的清單：各專案合併、同名一次、太長的不列", () => {
    expect(milestonesPath(7, "v1 & x")).toBe("/api/gitlab/milestones?project=7&q=v1%20%26%20x");
    const view = (path: string, items: [string, boolean][]) => ({ items: items.map(([title, group], i) => ({ id: i + 1, title, group })), more: false, project_id: 7, path });
    expect(milestoneTitles([view("g/a", [["v1", false], ["Q1", true]]), view("g/b", [["v1", false], ["Q1", true], ["v2", false], ["x".repeat(101), false]])])).toEqual([
      { title: "v1", note: "g/a" },
      { title: "Q1", note: "群組" },
      { title: "v2", note: "g/b" },
    ]);
  });
  const none = { labels: "", author: "", assignee: "", reviewer: "", milestone: "", target: "" };
  it("去掉空白與 @，label 以逗號分開並去除重複", () => {
    const r = parseFilters({ ...none, author: " @alice ", labels: "bug, workflow::in review，bug,,", milestone: " v1.0 ", target: "release/1" });
    expect(r.errors).toEqual({});
    expect(r.value).toEqual({ labels: ["bug", "workflow::in review"], author: "alice", assignee: "", reviewer: "", milestone: "v1.0", target: "release/1" });
  });
  it("套用中的 label 名稱含全形逗號時不拆開，其他的照樣以全形逗號分開", () => {
    const labels = (s: string) => parseFilters({ ...none, labels: s }, ["前端，後端"]).value.labels;
    expect(labels("前端，後端")).toEqual(["前端，後端"]);
    expect(labels("bug, 前端，後端 ,ui，ux")).toEqual(["bug", "前端，後端", "ui", "ux"]);
    expect(parseFilters({ ...none, labels: "前端，後端" }).value.labels).toEqual(["前端", "後端"]);
  });
  it("milestone 清單的專案：取目前列表上最先出現的 5 個，不是最早看過的；列表是空的時才用看過的", () => {
    const rows = (...ids: number[]) => ids.map((project_id) => ({ project_id }));
    expect(milestoneProjects(rows(9, 9, 2), [1, 2, 3, 4, 5, 9])).toEqual([9, 2]);
    expect(milestoneProjects(rows(7, 6, 5, 4, 3, 2), [])).toEqual([7, 6, 5, 4, 3]);
    expect(milestoneProjects([], new Map([[1, "a"], [2, "b"]]).keys())).toEqual([1, 2]);
  });
  it("不合格的值標在欄位上", () => {
    for (const [k, v] of [
      ["author", "a b"],
      ["assignee", "a&state=all"],
      ["reviewer", "王小明"],
      ["target", "../x"],
      ["target", "a b"],
      ["milestone", "x".repeat(101)],
      ["labels", Array.from({ length: 11 }, (_, i) => `l${i}`).join(",")],
    ] as const) expect(Object.keys(parseFilters({ ...none, [k]: v }).errors), v).toEqual([k]);
  });
  it("換類型時清掉 label 與只有 MR 有的", () => {
    expect(forKind({ ...LIST_FILTERS, labels: ["a"], author: "x", reviewer: "y", draft: "true", target: "main", sort: "created_asc" })).toEqual({ ...LIST_FILTERS, author: "x", sort: "created_asc" });
  });
});

describe("text", () => {
  it("describes news", () => {
    expect(newsText(null)).toBe("");
    expect(newsText({})).toBe("");
    expect(newsText({ notes: 2, push: true, pipeline: "failed", state: "merged" })).toBe("2 則新留言、新的 push、pipeline 失敗、已 merge");
  });

  it("splits scoped labels at the last ::", () => {
    expect(scopedLabel("workflow::in review")).toEqual({ scope: "workflow", value: "in review" });
    expect(scopedLabel("a::b::c")).toEqual({ scope: "a::b", value: "c" });
    expect(scopedLabel("bug")).toBeNull();
    expect(scopedLabel("::x")).toBeNull();
    expect(scopedLabel("x::")).toBeNull();
  });
});

describe("links", () => {
  const base = "https://gitlab.example.com";
  it("finds gitlab.url from an item URL", () => {
    expect(gitlabBase("https://gitlab.example.com/team/api/-/merge_requests/3", "team/api")).toBe(base);
    expect(gitlabBase("https://gitlab.example.com/gl/team/api/-/issues/3", "team/api")).toBe("https://gitlab.example.com/gl");
    expect(gitlabBase("javascript:alert(1)/team/api/-/x", "team/api")).toBeNull();
    expect(gitlabBase("https://u:p@g.example.com/team/api/-/x", "team/api")).toBeNull();
    expect(gitlabBase("https://g.example.com/other/-/x", "team/api")).toBeNull();
  });

  it("resolves only safe links", () => {
    expect(gitlabHref("https://example.com/a", base, "team/api")).toBe("https://example.com/a");
    expect(gitlabHref("/team/api/-/issues/1", base, "team/api")).toBe(`${base}/team/api/-/issues/1`);
    expect(gitlabHref("docs/a.md", base, "team/api")).toBe(`${base}/team/api/-/blob/HEAD/docs/a.md`);
    expect(gitlabHref("./docs/a.md#L3", base, "team/api")).toBe(`${base}/team/api/-/blob/HEAD/docs/a.md#L3`);
    expect(gitlabHref("uploads/abc/x.png", base, "team/api")).toBe(`${base}/team/api/uploads/abc/x.png`);
    expect(gitlabHref("../../../../../x", base, "team/api")).toBe(`${base}/x`);
    expect(gitlabHref("#section", base, "team/api")).toBeNull();
    expect(gitlabHref("docs/a.md", base, null)).toBeNull();
    for (const bad of ["javascript:alert(1)", "JaVaScRiPt:alert(1)", "data:text/html,x", "//evil.example.com/x", "http://example.com", "https://u:p@example.com", "vbscript:x", ""]) {
      expect(gitlabHref(bad, base, "team/api"), bad).toBeNull();
    }
    expect(gitlabHref("docs/a.md", null, null)).toBeNull();
    // http: 只限 gitlab.url 之下
    const http = "http://gitlab.lan";
    expect(gitlabHref("http://gitlab.lan/a", http, "p/q")).toBe("http://gitlab.lan/a");
    expect(gitlabHref("http://gitlab.lan.evil.com/a", http, "p/q")).toBeNull();
    expect(gitlabHref("http://other.lan/a", http, "p/q")).toBeNull();
  });

  it("detects uploads", () => {
    expect(isUpload("/uploads/abc/x.png")).toBe(true);
    expect(isUpload("/team/api/uploads/abc/x.png")).toBe(true);
    expect(isUpload("uploads/x.png")).toBe(true);
    expect(isUpload("/team/api/-/issues/1")).toBe(false);
  });

  it("links references", () => {
    expect(linkRefs("see !12 and #3, team/web!4 (@alice).", base, "team/api")).toEqual([
      "see ",
      { text: "!12", href: `${base}/team/api/-/merge_requests/12` },
      " and ",
      { text: "#3", href: `${base}/team/api/-/issues/3` },
      ", ",
      { text: "team/web!4", href: `${base}/team/web/-/merge_requests/4` },
      " (",
      { text: "@alice", href: `${base}/alice` },
      ").",
    ]);
    expect(linkRefs("a#3 x@y.com #0 #abc", base, "team/api")).toEqual(["a#3 x@y.com #0 #abc"]);
    expect(linkRefs("#3", null, "team/api")).toEqual(["#3"]);
    // 全形標點之後
    expect(linkRefs("相關：!41、@bob", base, "team/api")).toEqual([
      "相關：",
      { text: "!41", href: `${base}/team/api/-/merge_requests/41` },
      "、",
      { text: "@bob", href: `${base}/bob` },
    ]);
  });

  it("links references next to CJK text and punctuation", () => {
    const at = (s: string, path: string | null = null) => linkRefs(s, base, path).flatMap((x) => (typeof x === "string" ? [] : [x.text]));
    for (const s of ["g/p!12的修改", "看g/p!12", "「g/p!12」", "g/p!12：好", "g/p!12；", "g/p!12…", '"g/p!12"', "g/p!12、好", "《g/p!12》", "→g/p!12", "g/p!12|", "g/p!12。", "見 g/p!12."]) expect(at(s), s).toEqual(["g/p!12"]);
    expect(at("a/b/c.d!1和e_f/g-h#2")).toEqual(["a/b/c.d!1", "e_f/g-h#2"]);
    expect(at("g/.github!3 MR:g/p!1")).toEqual(["g/.github!3", "g/p!1"]);
    expect(at("問題#3請@bob看", "team/api")).toEqual(["#3", "@bob"]);
  });

  it("does not link things that only look like references", () => {
    const at = (s: string, path: string | null = null) => linkRefs(s, base, path).flatMap((x) => (typeof x === "string" ? [] : [x.href]));
    for (const s of ["g/p!12a", "g/p!0", "g/p!12345678901", "docs/a.md#3", "docs/a.md#3-標題", "docs/a#3-setup", "../../x!1", "g/../x!1", "/g/p!1", "~/g/p!1", "https://evil.example/g/p!1", "https://e.example/?x=g/p!1", "a%2Fg/p!1", "\\g/p!1", "g/./x!1", "g/.!1", "http://localhost:5173/docs/a#3", "localhost:5173/a#3", "git@host:g/p#3", "ssh.example.com:g/p#3"]) expect(at(s), s).toEqual([]);
    for (const s of ["x@y.com", "@types/node", "@typescript-eslint/parser", "@angular-devkit/core", "@alice@example.com", "&#39;", "a#3", "color:#123abc", "//#3"]) expect(at(s, "team/api"), s).toEqual([]);
    // 連結一律在 gitlab.url 之下
    for (const h of at("javascript:g/p!1 data:x/y#2 host@g/p!3 evil.example/a!4")) expect(h.startsWith(`${base}/`)).toBe(true);
  });

  it("stays fast on long input", () => {
    const t = performance.now();
    for (const s of ["a/".repeat(50_000), "a.".repeat(50_000), "@a.".repeat(30_000), "a.b:".repeat(30_000), "a:b/".repeat(30_000), "a-".repeat(50_000) + ":a/b", "!1".repeat(50_000)]) linkRefs(s, base, "team/api");
    expect(performance.now() - t).toBeLessThan(1000);
  });

  it("recognizes the bot by name, case-insensitively", () => {
    expect(isBot("Uran-Bot", "uran-bot")).toBe(true);
    expect(isBot("bob", "uran-bot")).toBe(false);
    expect(isBot("uran-bot", "")).toBe(false);
    expect(isBot("uran-bot", null)).toBe(false);
  });
});

describe("merge", () => {
  const o = { state: "opened", draft: false, has_conflicts: false, detailed_merge_status: "mergeable", discussions: [] } as unknown as GitLabOverview;
  it("explains why merge is disabled", () => {
    expect(mergeBlock(o)).toEqual({ ok: true, reason: "可以 merge" });
    expect(mergeBlock({ ...o, detailed_merge_status: "ci_must_pass" }).ok).toBe(false);
    expect(mergeBlock({ ...o, draft: true }).reason).toContain("Draft");
    expect(mergeBlock({ ...o, state: "merged" }).reason).toBe("已 merge");
    expect(mergeBlock({ ...o, has_conflicts: true }).reason).toBe("有衝突");
  });
});

describe("branches", () => {
  it("needs the prefix and a valid name", () => {
    // 同 proto 的 check_branch (proto/src/gitlab.rs)
    for (const ok of ["uran/12-fix", "uran/a_b.c", "uran/a/b"]) expect(checkBranch(ok, "uran/"), ok).toBeNull();
    for (const bad of ["uran/", "URAN/x", "feature/x", "uran/a..b", "uran/a b", "uran/x.lock", "uran/.x", "uran/a//b", "uran/x/", "uran/x.", "uran/-x", "uran/12-修正登入", "uran/fix#12", "uran/a+b", "uran/a@b", `uran/${"a".repeat(251)}`]) {
      expect(checkBranch(bad, "uran/"), bad).not.toBeNull();
    }
    expect(checkBranch("x", "")).not.toBeNull();
    expect(defaultBranch("uran/", 12, "Fix Login: SSO 壞了!")).toBe("uran/12-fix-login-sso");
    expect(defaultBranch("uran/", 3, "中文")).toBe("uran/3");
  });
});

describe("#/gitlab route", async () => {
  const { parseRoute, href } = await import("../src/lib/router");
  it("parses and builds the hash", () => {
    const r = parseRoute("#/gitlab?kind=issue&item=7%233");
    expect(r).toEqual({ page: "gitlab", query: { ...GITLAB_QUERY, kind: "issue", item: { kind: "issue", project: 7, iid: 3 } } });
    expect(href(r)).toBe("#/gitlab?kind=issue&item=7%233");
    expect(href({ page: "gitlab", query: GITLAB_QUERY })).toBe("#/gitlab");
    expect(parseRoute("#/gitlab?kind=bad")).toEqual({ page: "gitlab", query: GITLAB_QUERY });
    expect(parseRoute("#/gitlab/x")).toEqual({ page: "overview" });
  });
});

describe("批次分派", () => {
  const rows = [
    { kind: "mr" as const, project_id: 7, path: "g/app", iid: 1 },
    { kind: "issue" as const, project_id: 7, path: "g/app", iid: 1 },
    { kind: "mr" as const, project_id: 0, path: "g/other", iid: 2 },
  ];
  it("有專案 id 時送 id (core 以 id 確認已有進行中的任務)，否則送路徑", () => {
    expect(dispatchItems(rows)).toEqual([
      { kind: "mr", project: "7", iid: 1 },
      { kind: "issue", project: "7", iid: 1 },
      { kind: "mr", project: "g/other", iid: 2 },
    ]);
  });
  it("成功的列 (排隊、已指定) 不再送出，失敗的留著", () => {
    const results = [
      { kind: "mr", project: "7", iid: 1, state: "queued" },
      { kind: "issue", project: "7", iid: 1, state: "failed" },
      { kind: "mr", project: "g/other", iid: 2, state: "assigned" },
    ];
    expect(dispatchedRows(rows, results)).toEqual([rows[0], rows[2]]);
    expect(dispatchedRows(rows, [])).toEqual([]);
  });
});

describe("詳細的狀態", () => {
  it("GitLab 還在算能不能 merge 時才自動重讀", () => {
    const o = { kind: "mr" as const, state: "opened", draft: false, detailed_merge_status: "checking" };
    expect(mergePending(o)).toBe(true);
    expect(mergePending({ ...o, detailed_merge_status: "preparing" })).toBe(true);
    expect(mergePending({ ...o, detailed_merge_status: "mergeable" })).toBe(false);
    expect(mergePending({ ...o, draft: true })).toBe(false);
    expect(mergePending({ ...o, state: "merged" })).toBe(false);
  });

  it("沒有 diff：過大與沒有內容差異分開", () => {
    expect(emptyDiff({ diff: "+a", truncated: true })).toBeNull();
    expect(emptyDiff({ diff: "", collapsed: true })).toContain("內容過大");
    expect(emptyDiff({ diff: "" })).toContain("沒有內容差異");
  });

  it("pipeline 的每種狀態都有中文", () => {
    for (const s of ["created", "waiting_for_resource", "preparing", "pending", "running", "success", "failed", "canceling", "canceled", "skipped", "manual", "scheduled"]) expect(pipelineText(s), s).toMatch(/[一-鿿]/);
  });
});
