import { describe, expect, it } from "vitest";
import { unified } from "../src/lib/diff";
import { fileLabel, refOf } from "../src/lib/refs";
import { href, parseRoute } from "../src/lib/router";

const URL = "https://gitlab.example.com/";

describe("相關的連結", () => {
  it("檔案、MR、Issue、網址；其他照原文", () => {
    const file = refOf("src/auth/session.ts:12-20", URL);
    expect(file).toMatchObject({ kind: "file", file: { path: "src/auth/session.ts", from: 12, to: 20 } });
    expect(file.kind === "file" && fileLabel(file.file)).toBe("src/auth/session.ts:12-20");
    expect(refOf("/workspace/main/app/bin/run", URL)).toMatchObject({ kind: "file", file: { path: "/workspace/main/app/bin/run" } });
    expect(refOf("group/sub/app!12", URL)).toEqual({ kind: "link", text: "group/sub/app!12", href: "https://gitlab.example.com/group/sub/app/-/merge_requests/12" });
    expect(refOf("group/app#3", URL)).toMatchObject({ href: "https://gitlab.example.com/group/app/-/issues/3" });
    expect(refOf("https://github.com/a/b/pull/3", URL)).toMatchObject({ kind: "link", href: "https://github.com/a/b/pull/3" });
    for (const t of ["4f1c2ab", "!12", "group/app!12 與其他", "javascript:alert(1)", "http://a.example/", "https://u:p@a.example/", "data:text/html,x", "../../etc/passwd", "@root"]) expect(refOf(t, URL), t).toEqual({ kind: "text", text: t });
    // 沒有設定 GitLab，或網址不能用
    for (const base of [undefined, "", "javascript:alert(1)", "https://u:p@a.example"]) expect(refOf("group/app!12", base).kind).toBe("text");
  });
});

describe("一處修改", () => {
  const show = (a: string | null, b: string) => unified(a, b).map((l) => l.sign + l.text);
  it("刪除與新增依序排在一起", () => {
    expect(show("a\nb\nc\n", "a\nB\nc\nd\n")).toEqual([" a", "-b", "+B", " c", "+d"]);
    expect(show("a", "x\na")).toEqual(["+x", " a"]);
    expect(show("a\nb", "")).toEqual(["-a", "-b"]);
    expect(show("", "a")).toEqual(["+a"]);
    expect(show(null, "a\nb\n")).toEqual(["+a", "+b"]);
  });
  it("套用後等於修改後的內容", () => {
    const [a, b] = ["1\n2\n3\n2\n5", "2\n1\n2\n4\n5\n5"];
    const l = unified(a!, b!);
    expect(l.filter((x) => x.sign !== "+").map((x) => x.text).join("\n")).toBe(a);
    expect(l.filter((x) => x.sign !== "-").map((x) => x.text).join("\n")).toBe(b);
  });
});

it("對話中的一段：?at= 只認序號", () => {
  const id = "0f8fad5b-d9cb-469f-a165-70867728950e";
  expect(parseRoute(`#/chats/${id}?at=12`)).toEqual({ page: "chats", id, at: 12 });
  expect(href({ page: "chats", id, at: 12 })).toBe(`#/chats/${id}?at=12`);
  for (const bad of ["at=0", "at=-1", "at=1x", "at=012", "at=", "at=1&at=2", "at=9999999999999999"]) expect(parseRoute(`#/chats/${id}?${bad}`), bad).toEqual({ page: "chats", id });
});
