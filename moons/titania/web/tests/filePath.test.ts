import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { linkedPath, macPath, shortName, splitPaths, wholePath } from "../src/lib/filePath";
import { highlight, languageOf } from "../src/lib/highlight";
import { openedText } from "../src/lib/openFile";
import { mentionsOf } from "../src/lib/mentions";
import { Markdown } from "../src/lib/markdown";

const at = (path: string, from: number | null = null, to: number | null = null) => ({ path, from, to });

describe("檔案路徑", () => {
  it("整段是路徑", () => {
    expect(wholePath("/workspace/main/報告.md")).toEqual(at("/workspace/main/報告.md"));
    expect(wholePath("/workspace/main/app")).toEqual(at("/workspace/main/app"));
    expect(wholePath("src/a.ts:12")).toEqual(at("src/a.ts", 12));
    expect(wholePath("src/a.ts:12:5")).toEqual(at("src/a.ts", 12));
    expect(wholePath("src/a.ts:12-20")).toEqual(at("src/a.ts", 12, 20));
    expect(wholePath("./a.rs#L3-L9")).toEqual(at("./a.rs", 3, 9));
    expect(wholePath("src/index.js")).toEqual(at("src/index.js"));
    expect(wholePath("index.js:3")).toEqual(at("index.js", 3));
    expect(wholePath("package.json")).toEqual(at("package.json"));
    expect(wholePath("README.md")).toEqual(at("README.md"));
    expect(wholePath(".github/workflows/ci.yml")).toEqual(at(".github/workflows/ci.yml"));
    expect(wholePath("app/Containerfile")).toEqual(at("app/Containerfile"));
  });

  it("不是檔案的照原文", () => {
    for (const no of [
      "npm test", "cat /workspace/a.md", "https://x.test/a.md", "feature/login", "v0.10.0", "e.message", "Math.max", "group/app!12",
      "/secrets/key.txt", "/etc/passwd", "/home/agent/a.md", "~/a.md", "@scope/a.js", "-o a.md", "a=b.md", "$HOME/a.md", "*.md", "/workspace/", "/workspace2/a.md", "",
      "console.log", "res.json", "Node.js", ".md", "src/.md",
      "a\u202Eb.md", `${"a".repeat(1100)}.md`,
    ]) expect(wholePath(no), no).toBeNull();
  });

  it("文字中只認絕對路徑，接起來等於原文", () => {
    const paths = (s: string) => {
      const parts = splitPaths(s);
      expect(parts.map((p) => (typeof p === "string" ? p : p.text)).join("")).toBe(s);
      return parts.flatMap((p) => (typeof p === "string" ? [] : [p.ref]));
    };
    expect(paths("在 /workspace/main/a.md。還有 /tmp/b.png, 與 src/c.ts")).toEqual([at("/workspace/main/a.md"), at("/tmp/b.png")]);
    expect(paths("看/workspace/main/a.md裡面")).toEqual([at("/workspace/main/a.md")]);
    expect(paths("/workspace/main/a.ts:7 (見 /handoff/3/x.csv)")).toEqual([at("/workspace/main/a.ts", 7), at("/handoff/3/x.csv")]);
    expect(paths("/workspace/main/a.md、/workspace/main/b.md、第二點:3")).toEqual([at("/workspace/main/a.md"), at("/workspace/main/b.md")]);
    expect(paths("放在 /workspace/main/app，")).toEqual([at("/workspace/main/app")]);
    expect(paths("https://x.test/workspace/a.md 與 ~/workspace/a.md、/tmp/ 和 /secrets/a.md")).toEqual([]);
  });

  it("連結的網址", () => {
    expect(linkedPath("docs/%E5%A0%B1%E5%91%8A.md#L3")).toEqual(at("docs/報告.md", 3));
    for (const no of [null, "javascript:a.md", "//x.test/a.md", "%E0%A4%A.md", "data:text/html,a.md"]) expect(linkedPath(no)).toBeNull();
  });

  it("Thread 的標題是路徑、或含有路徑時，仍是 Thread", () => {
    const id = (n: number) => `${n}0000000-0000-4000-8000-000000000000`;
    const threads = [{ id: id(1), title: "修正 /workspace/main/a.md" }, { id: id(2), title: "design-notes.md" }];
    const mentions = mentionsOf(threads, null, id(9));
    const html = renderToStaticMarkup(createElement(Markdown, { source: "看 修正 /workspace/main/a.md 與「design-notes.md」", mentions, paths: true }));
    expect(html.match(/ch-mention/g)).toHaveLength(2);
    expect(html).not.toContain("<code>");
  });

  it("沒有開啟 paths，或不知道是哪段對話時照原文", () => {
    const html = (paths: boolean) => renderToStaticMarkup(createElement(Markdown, { source: "`a/b.md` /tmp/x.md [c](d.md)", paths }));
    expect(html(false)).toBe('<div class="md"><p><code>a/b.md</code> /tmp/x.md c</p></div>');
    expect(html(true)).toBe('<div class="md"><p><code>a/b.md</code> <code>/tmp/x.md</code> c</p></div>');
  });

  it("縮寫成檔名與行號，同名的另一個檔案多顯示資料夾", () => {
    const all = [at("api/README.md"), at("web/README.md"), at("/workspace/main/src/a.ts"), at("src/a.ts", 3, 9), at("x/api/z.md"), at("y/api/z.md")];
    expect(all.map((f) => shortName(f, all))).toEqual(["api/README.md", "web/README.md", "a.ts", "a.ts:3-9", "x/api/z.md", "y/api/z.md"]);
    expect(shortName(at("/workspace/main/app"), [])).toBe("app");
  });

  it("Mac 的路徑", () => {
    expect(macPath("看一下 /Users/me/ws/main/session.ts:10 的逾時")).toEqual({ text: "/Users/me/ws/main/session.ts:10", name: "session.ts" });
    expect(macPath("file:///Users/me/%E5%A0%B1.md")).toEqual({ text: "file:///Users/me/%E5%A0%B1.md", name: "報.md" });
    expect(macPath("/Users/me/a\\ b.md，謝謝")).toEqual({ text: "/Users/me/a\\ b.md", name: "a b.md" });
    for (const no of ["", "/workspace/main/a.md", "https://x.test/Users/me/a.md", "/Users/me", "~/a.md"]) expect(macPath(no), no).toBeNull();
  });

  it("開啟的結果", () => {
    const r = (state: "opened" | "missing" | "many", copy = false) => openedText({ state, copy, matches: [] });
    expect(r("opened")).toEqual({ ok: true, text: "已開啟" });
    expect(r("opened", true)).toEqual({ ok: true, text: "已開啟唯讀副本，改了不會寫回去" });
    expect(r("missing")).toMatchObject({ ok: false });
    expect(r("many")).toBe("many");
  });
});

describe("語法上色", () => {
  it("接起來等於原文，不產生 HTML", () => {
    for (const [name, text] of [["a.ts", "const a = `x${1}<b>`; // 註解\n"], ["a.py", "def f(x):\n  return 'é'\n"], ["a.html", "<script>alert(1)</script><style>a{b:c}</style>"], ["Dockerfile", "FROM a\n"], ["a.md", "# hi\n```js\nlet a\n```\n"], ["a.sh", "echo $(ls)"]] as const) {
      const list = highlight(text, languageOf(name));
      expect(list.map((t) => t.text).join("")).toBe(text);
      expect(list.some((t) => t.cls !== ""), name).toBe(true);
    }
    expect(highlight("const a = 1; // c", "typescript").filter((t) => t.cls !== "")).toEqual([{ cls: "k", text: "const" }, { cls: "n", text: "1" }, { cls: "c", text: "// c" }]);
  });

  it("不認得的語言與太大的檔案不上色", () => {
    for (const no of ["a.xyz", "constructor", "__proto__", "", "a.toString"]) expect(languageOf(no), no).toBeNull();
    expect(highlight("const a", null)).toEqual([{ cls: "", text: "const a" }]);
    expect(highlight("let a;".repeat(40_000), "typescript")).toHaveLength(1);
  });

  it("markdown 的程式碼區塊只在檢視時上色", () => {
    const html = (colors: boolean) => renderToStaticMarkup(createElement(Markdown, { source: "```ts\nconst a = '<b>'\n```", colors }));
    expect(html(false)).not.toContain("hl-k");
    expect(html(true)).toContain('<span class="hl-k">const</span>');
    expect(html(true)).toContain("&lt;b&gt;");
  });
});
