import { describe, expect, it } from "vitest";
import cmdRs from "../../../../core/src/commands/comment_reviews.rs?raw";
import daemonRs from "../../../../core/src/commands/daemon.rs?raw";
import storeRs from "../../../../core/src/comment_reviews.rs?raw";
import type { GitLabChange, CommentReviewView } from "../src/api/types";
import { foldRows, savedReview, type Item } from "../src/lib/chat";
import { errorText } from "../src/lib/coreText";
import { amount, brief, changeRows, codeAround, discussionOf, doneAt, doneText, line, openGroups, place, rowKey, type Review } from "../src/lib/reviews";

const view = (x: Partial<Review>): Review => ({ id: 1, agent: "main", chat: "a", title: "t", kind: "mr", project_id: 7, path: "g/app", iid: 1, source: "comment", file: null, line: null, old_side: false, discussion: null, reply_to: null, change: null, body: "b", edited: false, choice: null, state: "open", note: null, why: null, refs: [], created_ms: 1, updated_ms: 1, ...x });

const item = (name: string, keep = true) => ({ name, keep, starts: false });
const labels = (x: Partial<Review>) => view({ source: "labels", body: "", change: { add: [item("security"), item("uran", false)], remove: [item("old")] }, ...x });

describe("分組", () => {
  it("同一段對話、同一個 MR 一組；不同主機、對話、種類分開；處理完的不列", () => {
    const list = [view({ id: 3 }), view({ id: 1 }), view({ id: 2, kind: "issue" }), view({ id: 4, host: "nas" }), view({ id: 5, chat: "b" }), view({ id: 6, state: "sent" }), view({ id: 7, state: "sending" })];
    expect(openGroups(list).map((g) => g.items.map((c) => c.id))).toEqual([[1, 3], [2], [4], [5]]);
    expect(openGroups(list, "b").map((g) => g.items.map((c) => c.id))).toEqual([[5]]);
    expect(openGroups(null)).toEqual([]);
  });

  it("處理完的掛在該 MR 最後一則；還沒決定的不算", () => {
    const m = doneAt([view({ id: 2, state: "sent" }), view({ id: 5, state: "dropped" }), view({ id: 9 }), view({ id: 4, iid: 2, state: "sending" }), view({ id: 6, chat: "b", state: "sent" })], "a");
    expect([...m].map(([k, v]) => [k, v.map((c) => c.id)])).toEqual([[5, [2, 5]], [4, [4]]]);
  });

  it("結果的一行", () => {
    const of = (...s: string[]) => doneText(s.map((state) => view({ state })));
    expect(of("sent", "sent", "dropped")).toBe("已送出 2 則留言，略過 1 項");
    expect(of("dropped")).toBe("略過 1 項");
    expect(of("sending", "sent")).toBe("1 則留言送出中，已送出 1 則留言");
    // 變更只算採用的項目
    expect(doneText([view({ state: "sent" }), labels({ id: 2, state: "sent" })])).toBe("已送出 1 則留言、2 個 label，略過 1 項");
    expect(doneText([labels({ state: "dropped", choice: "drop" })])).toBe("略過 3 項");
  });
  it("變更：每一項、數量與一行的文字", () => {
    const r = changeRows([labels({ id: 2 }), view({ id: 3, source: "reviewers", change: { add: [item("alice")], remove: [] } })]);
    expect(r.map((x) => [rowKey(x), x.what, x.name, x.keep])).toEqual([
      ["2/add/0", "labels", "security", true],
      ["2/add/1", "labels", "uran", false],
      ["2/remove/0", "labels", "old", true],
      ["3/add/0", "reviewers", "alice", true],
    ]);
    // 略過的整筆都不留
    expect(changeRows([labels({ choice: "drop" })]).some((x) => x.keep)).toBe(false);
    expect(amount([view({}), labels({})])).toBe("1 則留言、3 個 label");
    expect(line(labels({}))).toBe("加上 security、uran；移除 old");
    expect(line(view({ body: "a" }))).toBe("a");
  });
});

describe("清單的文字", () => {
  it("第一行有字的，去掉 markdown 標記與隱藏字元", () => {
    expect(brief("\n```\n**token** 不該是 `None`\n下一行")).toBe("token 不該是 None");
    expect(brief("## 標題")).toBe("標題");
    expect(brief("a\u202eb")).not.toContain("\u202e");
  });
  it("位置", () => {
    expect(place(view({ file: "src/a/b.py", line: 4 }))).toBe("b.py:4");
    expect(place(view({ source: "reviewed" }))).toBe("審查的總結");
    expect(place(view({ reply_to: 3 }))).toBe("回覆");
    expect(place(view({}))).toBe("");
  });
});

describe("前後文", () => {
  const diff = ["@@ -1,2 +1,2 @@", " a", "-b", "+B", "@@ -10,4 +10,5 @@ fn", " j", " k", "+new", "-old", " l", " m", "\\ No newline at end of file"].join("\n");
  const changes: GitLabChange[] = [{ old_path: "o.rs", new_path: "n.rs", diff }];
  const at = (x: Partial<CommentReviewView>) => codeAround(changes, view({ file: "n.rs", ...x }))?.map((l) => `${l.at ? ">" : ""}${l.n}${l.sign}${l.text}`);
  it("新的一側、修改前的一側，只取同一段", () => {
    expect(at({ line: 12 })).toEqual(["10 j", "11 k", ">12+new", "12-old", "13 l"]);
    expect(at({ line: 12, old_side: true })).toEqual(["10 j", "11 k", "12+new", ">12-old", "13 l", "14 m"]);
    expect(at({ line: 2 })).toEqual(["1 a", "2-b", ">2+B"]);
  });
  it("不在 diff、沒有行號、沒有這個檔案", () => {
    expect(at({ line: 99 })).toBeUndefined();
    expect(at({ line: null })).toBeUndefined();
    expect(at({ file: "x.rs", line: 1 })).toBeUndefined();
  });
  it("回覆的討論：依討論串或留言找", () => {
    const list = [{ discussion_id: "d1", notes: [{ note_id: 1, author: "a", untrusted: false, body: "", created_at: "" }] }];
    expect(discussionOf(list, view({ discussion: "d1" }))).toBe(list[0]);
    expect(discussionOf(list, view({ reply_to: 1 }))).toBe(list[0]);
    expect(discussionOf(list, view({ reply_to: 2 }))).toBeNull();
    expect(discussionOf(list, view({}))).toBeNull();
  });
});

describe("對話中的留言", () => {
  const tool = (name: string, text: string, error = false): Item => ({ kind: "tool", seq: 1, tool: name, input: "{}", inputTruncated: false, summary: "", result: { text, truncated: false, error } }) as unknown as Item;
  it("只認 uran 的留言 tool 成功的結果", () => {
    expect(savedReview(tool("mcp__uran__comment", '{"review":4,"note":"x"}'))).toBe(4);
    expect(savedReview(tool("mcp__uran__review", "review: 5\nnote: x"))).toBe(5);
    expect(savedReview(tool("mcp__other__comment", '{"review":4}'))).toBeNull();
    expect(savedReview(tool("mcp__uran__comment", '{"review":4}', true))).toBeNull();
    expect(savedReview(tool("mcp__uran__comment", '{"review":-1}'))).toBeNull();
    expect(savedReview(tool("mcp__uran__comment", '{"note_id":4}'))).toBeNull();
  });
  it("掛著結果的 tool 呼叫不折疊", () => {
    const it4 = tool("mcp__uran__comment", '{"review":4}');
    expect(foldRows([it4], false, 0, true)[0]!.kind).toBe("fold");
    expect(foldRows([it4], false, 0, true, (x) => savedReview(x) === 4)[0]!.kind).toBe("item");
  });
});

it("core 的錯誤都有中文", () => {
  const src = cmdRs + storeRs + daemonRs;
  for (const [text, key] of [
    ["review 3 is not waiting", "is not waiting"],
    ["review 3 changed meanwhile; check it again", "changed meanwhile; check it again"],
    ["the comment contains a uran secret or hidden characters", "the comment contains a uran secret or hidden characters"],
    ["line 2 looks like a key (GitLab token); remove it first", "looks like a key"],
    ["uran stopped while sending; it may already be on GitLab, so check there before sending again", "it may already be on GitLab, so check there before sending again"],
    ["commenting outside tasks is off (gitlab.comment_any is deny)", "commenting outside tasks is off (gitlab.comment_any is deny)"],
    ["changing labels is off (gitlab.label_any is deny)", "changing labels is off (gitlab.label_any is deny)"],
    ["commenting on merge requests is off (gitlab.mr.comments is deny)", "is off (gitlab.{kind}.comments is deny)"],
    ["alice is not a trusted user or the bot", "is not a trusted user or the bot"],
  ] as const) {
    expect(src).toContain(key);
    expect(errorText(text), text).not.toBeNull();
    expect(errorText(text), text).not.toMatch(/comment|posted/);
  }
});
