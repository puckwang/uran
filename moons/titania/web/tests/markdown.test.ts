import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { gitlabUrlBase, setGitlabUrl } from "../src/lib/gitlabUrl";
import { GitLabMarkdown, Markdown, renderMarkdown, safeHref } from "../src/lib/markdown";

const html = (source: string) => renderToStaticMarkup(createElement(Markdown, { source }));

/** 程式碼區塊的複製按鈕 (固定的 markup，不含內容) */
const COPY = /<span class="md-copy"><button type="button" class="icon-btn copy-btn" aria-label="複製程式碼" title="複製程式碼"><svg [^<]*>(?:<path d="[^"<]*"><\/path>)+<\/svg><span class="sr-only" aria-live="polite"><\/span><\/button><\/span>/g;

/** 輸出中不可出現的 (可執行的 script、事件屬性、危險的 scheme、圖片)；程式碼區塊的複製按鈕除外 */
function assertInert(raw: string) {
  const out = raw.replace(COPY, "");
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
      '<div class="md"><h3 class="md-h1">標題</h3><p><strong>粗體</strong> <em>斜體</em> <code>code</code></p><ul><li>a</li><li>b</li></ul></div>',
    );
    expect(html("```js\nalert(1)\n```").replace(COPY, "<copy/>")).toBe('<div class="md"><div class="md-pre"><pre><code>alert(1)\n</code></pre><copy/></div></div>');
    expect(html("3. x\n4. y")).toBe('<div class="md"><ol start="3"><li>x</li><li>y</li></ol></div>');
    expect(html("> q\n\n---")).toBe('<div class="md"><blockquote><p>q</p></blockquote><hr/></div>');
  });

  it("表格：外層可捲動；欄的對齊換成 class (不產生 style)", () => {
    const out = html("|a|b|c|d|\n|:-|:-:|--:|-|\n|1|2|3|4|");
    expect(out).toContain('<div class="md-table"><table>');
    expect(out).toContain('<th>a</th><th class="md-center">b</th><th class="md-right">c</th><th>d</th>');
    expect(out).toContain('<td>1</td><td class="md-center">2</td><td class="md-right">3</td><td>4</td>');
    expect(out).not.toContain("style");
  });

  it("複製程式碼：不含結尾的換行，中間的換行保留", () => {
    const copied = (source: string) => {
      const found: string[] = [];
      const walk = (n: unknown): void => {
        if (Array.isArray(n)) return n.forEach(walk);
        const p = (n as { props?: { text?: unknown; label?: unknown; children?: unknown } } | null)?.props;
        if (!p) return;
        if (p.label === "程式碼") found.push(String(p.text));
        walk(p.children);
      };
      walk(renderMarkdown(source));
      return found;
    };
    expect(copied("```\nnpm i\n```")).toEqual(["npm i"]);
    expect(copied("```\na\nb\n\n```")).toEqual(["a\nb\n"]);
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

describe("中日韓文字旁的粗體", () => {
  const out = (source: string) => renderToStaticMarkup(createElement(Markdown, { source, linkify: true }));
  it("以全形標點結尾、後面緊接文字也變粗體", () => {
    for (const [src, want] of [
      ["**Major：**修正", "<strong>Major：</strong>修正"],
      ["結果**「完成」**了", "結果<strong>「完成」</strong>了"],
      ["共**3 項 (含測試)**通過", "共<strong>3 項 (含測試)</strong>通過"],
      ["- **Major：** 修正", "<strong>Major：</strong> 修正"],
      ["請~~（刪除）~~這行", "請<s>（刪除）</s>這行"],
      ["**A：**甲**B：**乙", "<strong>A：</strong>甲<strong>B：</strong>乙"],
    ] as const) expect(out(src), src).toContain(want);
  });
  it("其他照 CommonMark：內側是空白、沒有成對、算式、底線、code", () => {
    for (const src of ["甲 ** 乙 ** 丙", "**未結束：", "3 * 4 * 5", "變數_名稱_一", "`**甲：**乙`", "a**\"b\"**c"]) expect(out(src), src).not.toMatch(/<(strong|em)>/);
  });
  it("HTML 仍跳脫", () => {
    const h = out("**<img src=x onerror=alert(1)>：**甲");
    expect(h).toContain("<strong>&lt;img");
    assertInert(h);
  });
});

describe("對話中的 GitLab 參照與程式碼區塊", () => {
  const chat = (source: string, gitlabUrl: string | null, project: string | null = null) => {
    setGitlabUrl(null, gitlabUrl);
    return renderToStaticMarkup(createElement(Markdown, { source, linkify: true, project }));
  };
  const MR = "https://gitlab.example.com/team/web/-/merge_requests/4";
  it("有專案路徑的參照換成 gitlab.url 之下的連結", () => {
    const out = chat("修好 team/web!4 與 team/api#3", "https://gitlab.example.com/");
    expect(out).toContain('<a href="https://gitlab.example.com/team/web/-/merge_requests/4" rel="noopener noreferrer" target="_blank">team/web!4</a>');
    expect(out).toContain('<a href="https://gitlab.example.com/team/api/-/issues/3" rel="noopener noreferrer" target="_blank">team/api#3</a>');
    assertInert(out);
  });
  it("沒有專案路徑的 #3、!12 與 @user 不換 (不知道是哪個專案)；沒設定 gitlab.url 時都不換", () => {
    expect(chat("見 !12、#3 與 @alice", "https://gitlab.example.com")).not.toContain("<a ");
    expect(chat("team/web!4", null)).not.toContain("<a ");
  });
  it("緊接中文、標點、粗體與表格時也換", () => {
    for (const s of ["team/web!4的修改", "看team/web!4", "「team/web!4」", "team/web!4：完成", "**team/web!4**已合併", "修好**team/web!4**", "| MR |\n|---|\n|team/web!4|", "- team/web!4；"]) {
      const out = chat(s, "https://gitlab.example.com");
      expect(out, s).toContain(`<a href="${MR}" rel="noopener noreferrer" target="_blank">team/web!4</a>`);
      assertInert(out);
    }
    expect(chat("看my_team/my_app!4", "https://gitlab.example.com")).toContain(">my_team/my_app!4</a>");
  });
  it("內容屬於某個專案時，只有編號的也換", () => {
    expect(chat("同 !4，@alice", "https://gitlab.example.com", "team/web")).toContain(`<a href="${MR}" rel="noopener noreferrer" target="_blank">!4</a>，@alice`);
  });
  it("整段行內程式碼是一個參照時換；網址不能用的連結，裡面的參照也換", () => {
    expect(chat("`team/web!4`", "https://gitlab.example.com")).toContain(`<a href="${MR}" rel="noopener noreferrer" target="_blank"><code>team/web!4</code></a>`);
    expect(chat("[team/web!4](!4)", "https://gitlab.example.com")).toContain(`<a href="${MR}" rel="noopener noreferrer" target="_blank">team/web!4</a>`);
  });
  it("指令、程式碼區塊與連結內不換", () => {
    for (const s of ["`glab mr view team/web!4`", "`!4`"]) expect(chat(s, "https://gitlab.example.com")).not.toContain("<a ");
    expect(chat("[`team/web!4`](https://other.example/x)", "https://gitlab.example.com").match(/<a /g)?.length).toBe(1);
    expect(chat("```\nteam/web!4\n```", "https://gitlab.example.com")).not.toContain("<a ");
    const out = chat("[team/web!4](https://other.example/x)", "https://gitlab.example.com");
    expect(out.match(/<a /g)?.length).toBe(1);
    expect(out).toContain('href="https://other.example/x"');
  });
  it("對話中的相對連結不補成 gitlab.url (只接受 https)", () => {
    const out = chat("[x](/team/web) [y](uploads/a.png) [z](javascript:alert(1))", "https://gitlab.example.com");
    expect(out).not.toContain("<a ");
  });
  it("gitlab.url 的檢查", () => {
    expect(gitlabUrlBase("https://gitlab.example.com/")).toBe("https://gitlab.example.com");
    expect(gitlabUrlBase("http://10.0.0.5/gitlab")).toBe("http://10.0.0.5/gitlab");
    for (const bad of [null, 1, "", "gitlab.example.com", "javascript:alert(1)", "https://u:p@gitlab.example.com", "https://gitlab.example.com/?a=1", "https://gitlab.example.com/#x", "ftp://gitlab.example.com", "https://gitlab.example.com/a b"]) expect(gitlabUrlBase(bad)).toBeNull();
  });
  it("程式碼區塊附複製按鈕 (GitLab 的內容也有)", () => {
    expect(chat("```sh\nls\n```", null).match(COPY)?.length).toBe(1);
    expect(renderToStaticMarkup(createElement(GitLabMarkdown, { source: "    indented", gl: { base: null, path: null } })).match(COPY)?.length).toBe(1);
  });
});
