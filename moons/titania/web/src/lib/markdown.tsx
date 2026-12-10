// agent 提出的回覆 (markdown，不可信) 的預覽：markdown-it 解析成 token，再組成 React 元素。
// 不產生 HTML 字串、不用 dangerouslySetInnerHTML (CSP 的 Trusted Types 也不允許)：
// - 不解析 HTML (html: false)、不自動連結網址 (linkify: false)、不顯示圖片 (image 規則關閉)
// - 只認得下面列出的標籤，其他 token 以純文字顯示
// - 連結只接受 https:，其他 (javascript:、data:、相對路徑等) 只顯示文字；連結一律另開分頁且不帶 opener 與 referrer

import MarkdownIt, { type Token } from "markdown-it";
import { createElement, Fragment, type ReactNode } from "react";

const md = new MarkdownIt({ html: false, linkify: false, typographer: false, breaks: false });
md.disable(["image", "linkify", "html_block", "html_inline"], true);

/** 可以成為連結的網址：只有絕對的 https: (解析失敗、相對路徑、其他 scheme 都不行) */
export function safeHref(href: string | null | undefined): string | null {
  if (!href) return null;
  let u: URL;
  try {
    u = new URL(href);
  } catch {
    return null;
  }
  return u.protocol === "https:" && u.username === "" && u.password === "" ? u.href : null;
}

/** 開頭與結尾成對的區塊、行內標籤 (其他的只保留內容) */
const TAGS = new Set(["p", "h1", "h2", "h3", "h4", "h5", "h6", "ul", "ol", "li", "blockquote", "em", "strong", "s", "table", "thead", "tbody", "tr", "th", "td", "a"]);

interface Frame {
  token: Token;
  children: ReactNode[];
}

const attr = (t: Token, name: string): string | null => {
  const v = t.attrGet(name);
  return v === null ? null : String(v);
};

function element(f: Frame, key: number): ReactNode {
  const t = f.token;
  const tag = t.tag;
  // tight list 的段落 (hidden) 與不認得的標籤：只保留內容
  if (t.hidden || !TAGS.has(tag)) return createElement(Fragment, { key }, ...f.children);
  if (tag === "a") {
    const href = safeHref(attr(t, "href"));
    if (href === null) return createElement(Fragment, { key }, ...f.children);
    return createElement("a", { key, href, rel: "noopener noreferrer", target: "_blank" }, ...f.children);
  }
  if (tag === "ol") {
    const start = Number(attr(t, "start"));
    const props = Number.isInteger(start) && start >= 0 && start <= 1_000_000_000 ? { key, start } : { key };
    return createElement("ol", props, ...f.children);
  }
  return createElement(tag, { key }, ...f.children);
}

function build(tokens: Token[]): ReactNode[] {
  const root: ReactNode[] = [];
  const stack: Frame[] = [];
  let key = 0;
  const out = () => (stack.length > 0 ? stack[stack.length - 1]!.children : root);
  for (const t of tokens) {
    switch (t.type) {
      case "inline":
        out().push(createElement(Fragment, { key: key++ }, ...build(t.children ?? [])));
        break;
      case "text":
        out().push(t.content);
        break;
      case "softbreak":
        out().push("\n");
        break;
      case "hardbreak":
        out().push(createElement("br", { key: key++ }));
        break;
      case "code_inline":
        out().push(createElement("code", { key: key++ }, t.content));
        break;
      case "code_block":
      case "fence":
        out().push(createElement("pre", { key: key++ }, createElement("code", null, t.content)));
        break;
      case "hr":
        out().push(createElement("hr", { key: key++ }));
        break;
      default:
        if (t.nesting === 1) {
          stack.push({ token: t, children: [] });
        } else if (t.nesting === -1) {
          const f = stack.pop();
          if (f) out().push(element(f, key++));
        } else {
          // 不認得的 (例如規則關閉後仍出現的 html、image)：原文當純文字
          out().push(t.content);
        }
    }
  }
  // 沒有關閉的 (不應發生)：內容照樣顯示
  while (stack.length > 0) {
    const f = stack.pop()!;
    out().push(createElement(Fragment, { key: key++ }, ...f.children));
  }
  return root;
}

/** markdown 原文 → React 元素 */
export function renderMarkdown(source: string): ReactNode {
  return createElement(Fragment, null, ...build(md.parse(source, {})));
}

export function Markdown({ source, className }: { source: string; className?: string }) {
  return <div className={className ? `md ${className}` : "md"}>{renderMarkdown(source)}</div>;
}
