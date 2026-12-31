import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeAll, describe, expect, it } from "vitest";
import { setGitlabUrl } from "../src/lib/gitlabUrl";
import { MentionText } from "../src/components/ThreadMention";
import { Markdown } from "../src/lib/markdown";
import { mentionsOf, NO_MENTIONS, splitMentions } from "../src/lib/mentions";

const MAIN = "0f8fad5b-d9cb-469f-a165-70867728950e";
const CSV = "7c9e6679-7425-40de-944b-e07fc1f90ae7";
const CSV2 = "550e8400-e29b-41d4-a716-446655440000";
const LOGIN = "6ba7b810-9dad-41d1-80b4-00c04fd430c8";
const threads = [
  { id: CSV, title: "在報表頁加上匯出 CSV" },
  { id: CSV2, title: "在報表頁加上匯出 CSV 的測試" },
  { id: LOGIN, title: "登入" },
];
const m = mentionsOf(threads, MAIN, MAIN);
/** 提到的 Thread：[原文, 開啟的網址] */
const hits = (text: string, x = m) => splitMentions(text, x).flatMap((p) => (typeof p === "string" ? [] : [[p.text, p.target.href]]));
const side = (id: string) => `#/chats/${MAIN}?side=${id}`;

describe("對話中提到的 Thread", () => {
  it("標題：接在中文之間也認得；包含另一個標題時取完整的那個；接起來等於原文", () => {
    const text = "已請在報表頁加上匯出 CSV繼續，再看在報表頁加上匯出 CSV 的測試。";
    expect(hits(text)).toEqual([["在報表頁加上匯出 CSV", side(CSV)], ["在報表頁加上匯出 CSV 的測試", side(CSV2)]]);
    expect(splitMentions(text, m).map((p) => (typeof p === "string" ? p : p.text)).join("")).toBe(text);
  });

  it("其他主機的 Thread：開在那一台，id 前面可以寫主機", () => {
    const far = [{ id: CSV, title: "在報表頁加上匯出 CSV", host: "vm" }];
    const at = `#/chats/${MAIN}?side=vm/${CSV}`;
    const x = mentionsOf(far, MAIN, MAIN);
    expect(hits(`看 vm:${CSV}、vm/${CSV} 與 id:${CSV}，不是 lab/${CSV}、a/vm/${CSV}`, x)).toEqual([[`vm:${CSV}`, at], [`vm/${CSV}`, at], [CSV, at]]);
    expect(hits(CSV, mentionsOf(far, null, MAIN))).toEqual([[CSV, `#/h/vm/chats/${CSV}`]]);
  });

  it("短的標題與單一個英文字：成對的引號內才算，一般文字不誤認", () => {
    expect(hits("修正登入流程，登入後導回首頁")).toEqual([]);
    for (const q of ["「登入」", "『登入』", "“登入”", '"登入"']) expect(hits(`${q}做完了`)).toEqual([["登入", side(LOGIN)]]);
    for (const q of ["「登入流程」", "「登入』", "「登入", "登入」"]) expect(hits(q)).toEqual([]);
    const word = mentionsOf([{ id: CSV, title: "refactoring" }], null, MAIN);
    expect(hits("do some refactoring now", word)).toEqual([]);
    expect(hits('see "refactoring"', word)).toHaveLength(1);
  });

  it("頭尾是英數的標題：不從較長的字中間切開", () => {
    const x = mentionsOf([{ id: CSV, title: "fix login bug" }], null, MAIN);
    expect(hits("prefix login bugs; prefix login bug; fix login bugs", x)).toEqual([]);
    expect(hits("(fix login bug)", x)).toEqual([["fix login bug", `#/chats/${CSV}`]]);
  });

  it("id：完整或開頭 8 碼；不認網址、較長的 SHA、其他對話與自己", () => {
    expect(hits(`看 ${CSV} 與 6ba7b810。`)).toEqual([[CSV, side(CSV)], ["6ba7b810", side(LOGIN)]]);
    for (const t of [`https://x.example/${CSV}`, `${CSV}0`, "6ba7b8109dad", "a6ba7b810", "6ba7b81", MAIN, "deadbeef"]) expect(hits(t)).toEqual([]);
    expect(hits(CSV, mentionsOf(threads, null, CSV))).toEqual([]);
    // 開頭 8 碼相同：看不出是哪一段
    const twin = mentionsOf([{ id: CSV, title: "a" }, { id: CSV.replace(/.$/, "8"), title: "b" }], null, MAIN);
    expect(hits("7c9e6679", twin)).toEqual([]);
    expect(hits(CSV, twin)).toHaveLength(1);
  });

  it("標題相同的看不出是哪一段：只認 id", () => {
    const x = mentionsOf([1, 2, 3].map((i) => ({ id: CSV.replace(/.$/, String(i)), title: "調查 CI 變慢的原因" })), null, MAIN);
    expect(hits("調查 CI 變慢的原因", x)).toEqual([]);
    expect(hits(CSV.replace(/.$/, "2"), x)).toHaveLength(1);
  });

  it("重複的標題與自己的標題包含另一個標題：不認成被包含的那個", () => {
    const long = "在報表頁加上匯出 CSV 的測試";
    const x = mentionsOf([...threads, { id: MAIN, title: long }], null, "x");
    expect(hits(`${long} 失敗了`, x)).toEqual([]);
    expect(hits(`${long} 失敗了`, mentionsOf(threads, null, CSV2))).toEqual([]);
    expect(hits("在報表頁加上匯出 CSV 失敗了", x)).toHaveLength(1);
  });

  it("標題裡的正規表示式字元照字面比對；沒有 Thread 或標題空白時照原文", () => {
    // ASCII 的標點都要能當標題 (`u` flag 下多餘的跳脫是語法錯誤，整頁會壞掉)
    for (let c = 0x21; c < 0x7f; c++) {
      const title = `修正 re${String.fromCharCode(c)}login 逾時`;
      expect(hits(`看${title}。`, mentionsOf([{ id: CSV, title }], null, MAIN))).toEqual([[title, `#/chats/${CSV}`]]);
    }
    const x = mentionsOf([{ id: CSV, title: "修 a.*b (c|d) [e] \\w+ ^$ {2}?" }], null, MAIN);
    expect(hits("修 a.*b (c|d) [e] \\w+ ^$ {2}?", x)).toHaveLength(1);
    expect(hits("修 aXXb c e w", x)).toEqual([]);
    expect(splitMentions("文字", NO_MENTIONS)).toEqual(["文字"]);
    expect(splitMentions("文字", mentionsOf([{ id: CSV, title: " " }], null, MAIN))).toEqual(["文字"]);
  });
});

describe("提到的 Thread 的畫面", () => {
  beforeAll(() => setGitlabUrl(null, "https://gitlab.example.com"));
  const md = (source: string, x = m) => renderToStaticMarkup(createElement(Markdown, { source, linkify: true, mentions: x }));

  it("Agent 的回覆：文字、粗體、整段的行內程式碼換成標籤；id 顯示標題", () => {
    expect(md("**在報表頁加上匯出 CSV** 完成").match(/class="ch-mention"/g)).toHaveLength(1);
    expect(md(`\`${CSV}\``)).toContain(">在報表頁加上匯出 CSV</a>");
    expect(md(`\`${CSV}\``)).not.toContain("<code>");
  });

  it("程式碼區塊、指令的一部分與連結內不換 (沒有巢狀的連結)", () => {
    for (const s of [`\`\`\`\n${CSV}\n\`\`\``, `\`cat ${CSV}\``, `[在報表頁加上匯出 CSV](https://example.com/)`, `[\`${CSV}\`](https://example.com/)`, `https://example.com/${CSV}`]) expect(md(s)).not.toContain("ch-mention");
  });

  it("標題含 GitLab 參照：整個是 Thread；其他地方的參照照常成為連結", () => {
    const out = md("審 team/web!42 的權限，另看 team/web!7", mentionsOf([{ id: CSV, title: "審 team/web!42 的權限" }], MAIN, MAIN));
    expect(out.match(/<a /g)).toHaveLength(2);
    expect(out).not.toContain("merge_requests/42");
    expect(out).toContain("merge_requests/7");
  });

  it("繞過：標題與 id 的內容不會成為 HTML 或別的網址", () => {
    const x = mentionsOf([{ id: 'x"><img src=x onerror=alert(1)>', title: '<img src=x onerror=alert(1)> "javascript:alert(1)"' }, { id: CSV, title: "看\u202e不見的字元標題" }], MAIN, MAIN);
    const evil = '<img src=x onerror=alert(1)> "javascript:alert(1)"';
    for (const out of [md(evil, x), renderToStaticMarkup(createElement(MentionText, { text: evil, mentions: x }))]) {
      expect(out).toContain("ch-mention");
      expect(out).not.toMatch(/<img/);
      expect(out).not.toMatch(/href="(?!#\/chats\/)/);
    }
    expect(md(CSV, x)).not.toContain("\u202e");
  });

  it("你的訊息：純文字，不解析 markdown", () => {
    const out = renderToStaticMarkup(createElement(MentionText, { text: "**看** 「登入」\n下一行", mentions: m }));
    expect(out).toMatch(/^\*\*看\*\* 「<a class="ch-mention" href="[^"]+" title="開啟 Thread：登入">.*登入<\/a>」\n下一行$/);
  });
});
