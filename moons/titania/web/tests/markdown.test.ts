import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { GitLabMarkdown, Markdown, safeHref } from "../src/lib/markdown";

const html = (source: string) => renderToStaticMarkup(createElement(Markdown, { source }));

/** 輸出中不可出現的 (可執行的 script、事件屬性、危險的 scheme、圖片) */
function assertInert(out: string) {
  expect(out).not.toMatch(/<script/i);
  expect(out).not.toMatch(/<img/i);
  expect(out).not.toMatch(/<iframe|<object|<embed|<svg|<style|<link|<meta|<form|<input/i);
  // 標籤內 (不是跳脫後的文字) 的屬性
  expect(out).not.toMatch(/<[^>]*\son[a-z]+=/i);
  expect(out).not.toMatch(/<[^>]*href="(?!https:)/i);
  expect(out).not.toMatch(/<[^>]*src=/i);
}

describe("回覆的 markdown 預覽", () => {
  it("一般的 markdown", () => {
    expect(html("# 標題\n\n**粗體** _斜體_ `code`\n\n- a\n- b")).toBe(
      '<div class="md"><h1>標題</h1><p><strong>粗體</strong> <em>斜體</em> <code>code</code></p><ul><li>a</li><li>b</li></ul></div>',
    );
    expect(html("```js\nalert(1)\n```")).toBe('<div class="md"><pre><code>alert(1)\n</code></pre></div>');
    expect(html("3. x\n4. y")).toBe('<div class="md"><ol start="3"><li>x</li><li>y</li></ol></div>');
    expect(html("> q\n\n---")).toBe('<div class="md"><blockquote><p>q</p></blockquote><hr/></div>');
  });

  it("https 的連結另開分頁、不帶 opener 與 referrer", () => {
    expect(html("[doc](https://example.com/a?b=1)")).toBe(
      '<div class="md"><p><a href="https://example.com/a?b=1" rel="noopener noreferrer" target="_blank">doc</a></p></div>',
    );
    expect(html("<https://example.com>")).toContain('<a href="https://example.com/" rel="noopener noreferrer" target="_blank">');
    expect(html("[r][1]\n\n[1]: https://example.com/r")).toContain('href="https://example.com/r"');
  });

  it("繞過：HTML、事件屬性、script 一律是文字", () => {
    for (const src of [
      "<script>alert(1)</script>",
      "<img src=x onerror=alert(1)>",
      '<a href="javascript:alert(1)">x</a>',
      "<svg onload=alert(1)>",
      "<iframe src=https://evil.example></iframe>",
      "<div>\n<script>alert(1)</script>\n</div>",
      "x <b onmouseover=alert(1)>y</b>",
      "<style>body{display:none}</style>",
    ]) {
      const out = html(src);
      assertInert(out);
      expect(out, src).toContain("&lt;");
    }
  });

  it("繞過：非 https 的連結只顯示文字", () => {
    for (const src of [
      "[x](javascript:alert(1))",
      "[x](JaVaScRiPt:alert(1))",
      "[x](&#106;avascript:alert(1))",
      "[x](&#x6A;avascript:alert(1))",
      "[x](java\tscript:alert(1))",
      "[x](  javascript:alert(1))",
      "[x](vbscript:msgbox(1))",
      "[x](data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==)",
      "[x](http://example.com)",
      "[x](//evil.example)",
      "[x](/relative)",
      "[x](file:///etc/passwd)",
      "[x](https://user:pass@example.com)",
      "<javascript:alert(1)>",
      "<data:text/html,x>",
      "[r][1]\n\n[1]: javascript:alert(1)",
      "[r][1]\n\n[1]: &#106;avascript:alert(1)",
      "https://example.com",
      "www.example.com",
    ]) {
      const out = html(src);
      assertInert(out);
      expect(out, src).not.toContain("<a ");
    }
  });

  it("繞過：圖片不產生 <img> (https 的也不行)", () => {
    for (const src of ["![img](https://x.example/a.png)", "![img][1]\n\n[1]: https://x.example/a.png", "[![img](https://x.example/a.png)](https://example.com)"]) {
      const out = html(src);
      assertInert(out);
    }
    expect(html("![alt](https://x.example/a.png)")).toContain("alt");
  });

  it("HTML entity 不會變成標籤", () => {
    const out = html("&lt;script&gt;alert(1)&lt;/script&gt; &#60;img src=x onerror=alert(1)&#62;");
    assertInert(out);
    expect(out).toContain("&lt;script&gt;");
  });

  it("safeHref 只接受絕對的 https:", () => {
    expect(safeHref("https://example.com/x")).toBe("https://example.com/x");
    expect(safeHref("HTTPS://EXAMPLE.com")).toBe("https://example.com/");
    for (const h of [null, undefined, "", "javascript:alert(1)", "http://x", "//x", "/x", "x", "data:,x", " https://x", "https://u:p@x"]) {
      if (h === " https://x") continue; // URL 會去掉前後空白：仍是 https，可以
      expect(safeHref(h), String(h)).toBeNull();
    }
  });
});

describe("對話的回覆：自動連結網址", () => {
  const chat = (source: string) => renderToStaticMarkup(createElement(Markdown, { source, linkify: true }));

  it("文字中的 https 網址成為連結 (例如 GitLab 的 MR)", () => {
    expect(chat("開了 https://gitlab.example.com/team/app/-/merge_requests/42 請看")).toBe(
      '<div class="md"><p>開了 <a href="https://gitlab.example.com/team/app/-/merge_requests/42" rel="noopener noreferrer" target="_blank">https://gitlab.example.com/team/app/-/merge_requests/42</a> 請看</p></div>',
    );
  });

  it("預設 (回覆預覽) 不自動連結", () => {
    expect(html("https://example.com")).toBe('<div class="md"><p>https://example.com</p></div>');
  });

  it.each([
    "http://example.com/x",
    "javascript:alert(1)",
    "JaVaScRiPt:alert(1)",
    "data:text/html,<script>alert(1)</script>",
    "//evil.example/x",
    "example.com",
    "www.example.com",
    "user@example.com",
    "mailto:a@example.com",
    "vbscript:msgbox(1)",
    "file:///etc/passwd",
    "ｈttps://example.com",
  ])("不是 https 的網址或沒有 scheme 的不成為連結：%s", (src) => {
    const out = chat(src);
    assertInert(out);
    expect(out).not.toContain("<a ");
  });

  it("帶帳密的網址不連到帳密後的主機 (linkify 只取到冒號前，連結文字與 href 相同)", () => {
    const out = chat("https://user:pw@example.com/");
    assertInert(out);
    expect(out).not.toMatch(/href="[^"]*example\.com/);
    expect(out).not.toMatch(/href="[^"]*pw@/);
  });

  it("程式碼內的網址不連結", () => {
    expect(chat("`https://example.com`")).not.toContain("<a ");
  });
});

describe("GitLab 的內容", () => {
  const gl = { base: "https://gitlab.example.com", path: "team/api" };
  const out = (source: string) => renderToStaticMarkup(createElement(GitLabMarkdown, { source, gl }));
  it("待辦清單只在清單項目的開頭", () => {
    expect(out("- [x] 單元測試\n- [ ] 文件")).toBe(
      '<div class="md"><ul><li><input type="checkbox" disabled="" readOnly="" class="md-task" checked=""/>單元測試</li><li><input type="checkbox" disabled="" readOnly="" class="md-task"/>文件</li></ul></div>',
    );
    expect(out("[x] 不在清單")).toBe('<div class="md"><p>[x] 不在清單</p></div>');
  });

  it("相對路徑、參照與附件", () => {
    expect(out("[doc](docs/a.md) see !12 @bob")).toBe(
      '<div class="md"><p><a href="https://gitlab.example.com/team/api/-/blob/HEAD/docs/a.md" rel="noopener noreferrer" target="_blank">doc</a> see <a href="https://gitlab.example.com/team/api/-/merge_requests/12" rel="noopener noreferrer" target="_blank">!12</a> <a href="https://gitlab.example.com/bob" rel="noopener noreferrer" target="_blank">@bob</a></p></div>',
    );
    expect(out("![shot](/uploads/abc/x.png)")).toBe(
      '<div class="md"><p>!<a href="https://gitlab.example.com/uploads/abc/x.png" rel="noopener noreferrer" target="_blank">在 GitLab 看 ↗</a></p></div>',
    );
    // 連結文字內的參照不再換 (不產生巢狀連結)
    expect(out("[see #3](https://example.com)")).toBe('<div class="md"><p><a href="https://example.com/" rel="noopener noreferrer" target="_blank">see #3</a></p></div>');
    // code 內不換
    expect(out("`#3`")).toBe('<div class="md"><p><code>#3</code></p></div>');
  });

  it("危險的連結只顯示文字", () => {
    for (const s of ["[x](javascript:alert(1))", "[x](//evil.example.com)", "[x](http://evil.example.com)", "<img src=x onerror=alert(1)>", "[x](data:text/html,<script>)"]) {
      const o = out(s);
      assertInert(o);
      expect(o).not.toContain("evil.example.com\"");
    }
  });
});
