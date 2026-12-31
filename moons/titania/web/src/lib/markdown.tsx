// agent 提出的回覆 (markdown，不可信) 的預覽：markdown-it 解析成 token，再組成 React 元素。
// 不產生 HTML 字串、不用 dangerouslySetInnerHTML (CSP 的 Trusted Types 也不允許)：
// - 不解析 HTML (html: false)、不顯示圖片 (image 規則關閉)；只有對話 (`linkify`) 自動連結有 scheme 的網址 (不猜沒有 scheme 的網域)
// - 只認得下面列出的標籤，其他 token 以純文字顯示
// - 連結只接受 https:，其他 (javascript:、data:、相對路徑等) 只顯示文字；連結一律另開分頁且不帶 opener 與 referrer
// - 程式碼區塊附「複製」按鈕 (區塊的原文，不含結尾的換行：貼到終端機不會直接執行)

import MarkdownIt, { type Token } from "markdown-it";
import { createElement, Fragment, memo, type ReactNode } from "react";
import { FilePath } from "../components/FilePath";
import { ThreadMention } from "../components/ThreadMention";
import { CopyButton } from "../components/ui";
import { linkedPath, splitPaths, wholePath, type FileRef } from "./filePath";
import { gitlabHref, isUpload, linkRefs } from "./gitlab";
import { useGitlabBase } from "./gitlabUrl";
import { highlight, languageOf } from "./highlight";
import { splitMentions, type Mentions } from "./mentions";

const md = new MarkdownIt({ html: false, linkify: false, typographer: false, breaks: false });
md.disable(["image", "linkify", "html_block", "html_inline"], true);
/** 對話用：另外自動連結網址 (同樣經 safeHref，只有 https 會成為連結) */
const chatMd = new MarkdownIt({ html: false, linkify: true, typographer: false, breaks: false });
chatMd.disable(["image", "html_block", "html_inline"], true);
chatMd.linkify.set({ fuzzyLink: false, fuzzyEmail: false, fuzzyIP: false });

const CJK = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Bopomofo}\u3001-\u303F\uFF01-\uFFEF]/u;
const CJK_PUNCT = /[\u3001-\u303F\uFF01-\uFF0F\uFF1A-\uFF20\uFF3B-\uFF40\uFF5B-\uFF65]/u;

/**
 * CommonMark 以空白與標點判斷 `**` 是開頭還是結尾，中日韓文字不以空白分詞，`**重點：**內容` 因此不會變粗體。
 * 與中日韓文字相鄰、或內側是全形標點時也算 (`*`、`~`；`_` 照 CommonMark)。
 */
for (const m of [md, chatMd]) {
  m.inline.State = class extends m.inline.State {
    override scanDelims(start: number, canSplitWord: boolean) {
      const r = super.scanDelims(start, canSplitWord);
      if (!canSplitWord) return r;
      const prev = [...this.src.slice(Math.max(0, start - 2), start)].pop() ?? " ";
      const end = start + r.length;
      const next = end < this.posMax ? String.fromCodePoint(this.src.codePointAt(end)!) : " ";
      r.can_open ||= !/\s/.test(next) && (CJK.test(prev) || CJK_PUNCT.test(next));
      r.can_close ||= !/\s/.test(prev) && (CJK.test(next) || CJK_PUNCT.test(prev));
      return r;
    }
  };
}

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

/** GitLab 的內容 (docs/web/gitlab.md「內容的顯示」)：相對路徑補成 gitlab.url 之下、參照換成連結、附件連回 GitLab */
export interface GitLabContext {
  /** `gitlab.url` (null：不補相對路徑、不換參照) */
  base: string | null;
  /** 專案的路徑 (`!12`、`#3` 與相對路徑的專案) */
  path: string | null;
  /**
   * 對話 (Agent 的回覆，不是 GitLab 的內容)：連結照 safeHref (不補相對路徑、不當附件)，不換 `@user`；
   * `!12`、`#3` 看不出是哪個專案，`path` 為 null 時不換
   */
  chat?: boolean;
}

const link = (key: number, href: string, children: ReactNode[]) => createElement("a", { key, href, rel: "noopener noreferrer", target: "_blank" }, ...children);

/** 連結的網址；不能用時為 null */
const usable = (raw: string | null, gl: GitLabContext | null): string | null => (gl !== null && gl.chat !== true ? gitlabHref(raw, gl.base, gl.path) : safeHref(raw));

function element(f: Frame, key: number, gl: GitLabContext | null, paths: FileRef[] | null): ReactNode {
  const t = f.token;
  const tag = t.tag;
  // tight list 的段落 (hidden) 與不認得的標籤：只保留內容
  if (t.hidden || !TAGS.has(tag)) return createElement(Fragment, { key }, ...f.children);
  if (tag === "a") {
    const raw = attr(t, "href");
    const gitlab = gl !== null && gl.chat !== true;
    const href = usable(raw, gl);
    if (href === null) {
      const file = paths === null ? null : linkedPath(raw);
      return file === null || paths === null ? createElement(Fragment, { key }, ...f.children) : createElement(FilePath, { key, file, all: also(paths, file) }, ...f.children);
    }
    // 圖片、影片、附件：不在 uran 載入
    if (gitlab && raw !== null && isUpload(raw)) return link(key, href, ["在 GitLab 看 ↗"]);
    return link(key, href, f.children);
  }
  if (tag === "ol") {
    const raw = attr(t, "start");
    const start = raw === null || raw === "" ? NaN : Number(raw);
    const props = Number.isInteger(start) && start >= 0 && start <= 1_000_000_000 ? { key, start } : { key };
    return createElement("ol", props, ...f.children);
  }
  // 內容的標題降兩級 (`#` 為 h3)：不和頁面自己的 h1、h2 混在一起；大小以 class 維持
  const h = /^h([1-6])$/.exec(tag);
  // 表格：外層可以左右捲動；欄的對齊 (`:-:`、`--:`) 由 markdown-it 寫在 style，只認得 center、right，換成 class
  if (tag === "table") return createElement("div", { key, className: "md-table" }, createElement("table", null, ...f.children));
  const align = tag === "th" || tag === "td" ? /^text-align:(center|right)$/.exec(attr(t, "style") ?? "") : null;
  if (align) return createElement(tag, { key, className: `md-${align[1]}` }, ...f.children);
  if (h) return createElement(`h${Math.min(6, Number(h[1]) + 2)}`, { key, className: `md-${tag}` }, ...f.children);
  return createElement(tag, { key }, ...f.children);
}

const TASK_RE = /^\[([ xX])\] /;

/** 目前在清單項目的段落中 (li > p) */
const inListItem = (stack: Frame[]) => stack.length >= 2 && stack[stack.length - 1]!.token.tag === "p" && stack[stack.length - 2]!.token.tag === "li";

/** 上色的程式碼 */
export const colored = (text: string, language: string | null): ReactNode[] => highlight(text, language).map((t, i) => (t.cls === "" ? t.text : createElement("span", { key: i, className: `hl-${t.cls}` }, t.text)));

/** 記下這則訊息的路徑：畫出來時已經收齊，同名的檔案才分得出來 */
const also = (all: FileRef[], file: FileRef): FileRef[] => (all.push(file), all);

/** `paths`：路徑成為可以開的縮寫，並收集在這裡；`colors`：程式碼區塊依標示的語言上色 */
function build(tokens: Token[], gl: GitLabContext | null = null, mentions: Mentions | null = null, paths: FileRef[] | null = null, colors = false): ReactNode[] {
  const root: ReactNode[] = [];
  const stack: Frame[] = [];
  let key = 0;
  const out = () => (stack.length > 0 ? stack[stack.length - 1]!.children : root);
  const refs = (text: string) => {
    if (gl === null) out().push(text);
    else for (const seg of linkRefs(text, gl.base, gl.path, gl.chat !== true)) out().push(typeof seg === "string" ? seg : link(key++, seg.href, [seg.text]));
  };
  /** 整段行內程式碼就是一個參照 (Agent 常這樣寫)；GitLab 的內容照 GitLab 的規則，不換 */
  const refCode = (text: string): ReactNode => {
    if (gl === null || gl.chat !== true) return null;
    const [one, more] = linkRefs(text, gl.base, gl.path, false);
    return more === undefined && typeof one === "object" ? link(key++, one.href, [createElement("code", { key: 0 }, text)]) : null;
  };
  /** 在連結裡。網址不能用的 (相對路徑等) 只顯示文字，裡面的參照照樣換 */
  const inLink = () => stack.some((f) => f.token.tag === "a" && (usable(attr(f.token, "href"), gl) !== null || (paths !== null && linkedPath(attr(f.token, "href")) !== null)));
  const files = (text: string) => {
    if (paths === null) refs(text);
    else for (const p of splitPaths(text)) typeof p === "string" ? refs(p) : out().push(createElement(FilePath, { key: key++, file: p.ref, all: also(paths, p.ref) }));
  };
  const said = (text: string) => {
    // Thread 先換：標題裡可以有 GitLab 參照與檔案路徑
    if (mentions === null) files(text);
    else for (const p of splitMentions(text, mentions)) typeof p === "string" ? files(p) : out().push(createElement(ThreadMention, { key: key++, ...p }));
  };
  for (const t of tokens) {
    switch (t.type) {
      case "inline": {
        let children = t.children ?? [];
        // 待辦清單 (`- [ ]`、`- [x]`)：清單項目的開頭換成不能勾的核取方塊
        const task = inListItem(stack) ? TASK_RE.exec(children[0]?.type === "text" ? children[0].content : "") : null;
        if (task) {
          const first = Object.assign(Object.create(Object.getPrototypeOf(children[0]!)), children[0], { content: children[0]!.content.slice(task[0].length) }) as Token;
          children = [first, ...children.slice(1)];
          out().push(createElement("input", { key: key++, type: "checkbox", disabled: true, readOnly: true, checked: task[1] !== " ", className: "md-task" }));
        }
        out().push(createElement(Fragment, { key: key++ }, ...build(children, gl, mentions, paths, colors)));
        break;
      }
      case "text":
        // 連結內不再換參照、Thread 與檔案 (不產生巢狀的連結)
        if (inLink()) out().push(t.content);
        else said(t.content);
        break;
      case "softbreak":
        out().push("\n");
        break;
      case "hardbreak":
        out().push(createElement("br", { key: key++ }));
        break;
      case "code_inline": {
        // 整段就是一個 Thread 的標題或 id 時才換；指令的一部分照原文
        const linked = inLink();
        const p = mentions === null || linked ? [] : splitMentions(t.content, mentions);
        const mention = p.length === 1 && typeof p[0] === "object" ? p[0] : null;
        const file = paths !== null && !linked && mention === null ? wholePath(t.content) : null;
        if (file !== null) out().push(createElement(FilePath, { key: key++, file, all: also(paths!, file) }));
        else if (mention !== null) out().push(createElement(ThreadMention, { key: key++, ...mention }));
        else out().push((linked ? null : refCode(t.content)) ?? createElement("code", { key: key++ }, t.content));
        break;
      }
      case "code_block":
      case "fence":
        out().push(
          createElement(
            "div",
            { key: key++, className: "md-pre" },
            createElement("pre", null, createElement("code", null, ...(colors ? colored(t.content, languageOf(t.info.trim().split(/\s/)[0] ?? "")) : [t.content]))),
            createElement("span", { className: "md-copy" }, createElement(CopyButton, { text: t.content.replace(/\n$/, ""), label: "程式碼" })),
          ),
        );
        break;
      case "hr":
        out().push(createElement("hr", { key: key++ }));
        break;
      default:
        if (t.nesting === 1) {
          stack.push({ token: t, children: [] });
        } else if (t.nesting === -1) {
          const f = stack.pop();
          if (f) out().push(element(f, key++, gl, paths));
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

/** markdown 原文 → React 元素 (`gl`：GitLab 的內容；`mentions`：提到時標示的 Thread；`paths`：檔案路徑可以打開；`colors`：程式碼上色) */
export function renderMarkdown(source: string, gl: GitLabContext | null = null, linkify = false, mentions: Mentions | null = null, paths = false, colors = false): ReactNode {
  return createElement(Fragment, null, ...build((linkify ? chatMd : md).parse(source, {}), gl, mentions, paths ? [] : null, colors));
}

/** GitLab 的描述與留言 */
export function GitLabMarkdown({ source, gl }: { source: string; gl: GitLabContext }) {
  return <div className="md">{renderMarkdown(source, gl)}</div>;
}

/**
 * linkify：自動連結文字中的 https 網址 (對話的回覆，例如 GitLab 的 MR 網址)；
 * `group/project!12`、`group/project#3` 一律換成 gitlab.url 之下的連結；只有 `!12`、`#3` 時看不出是哪個專案，
 * 內容屬於某個專案時 (`project`) 才換。
 * mentions：把提到的 Thread 換成標籤 (同一組 Thread 要傳同一個物件)。
 * paths：檔案路徑可以打開與複製 (外層要有 FilesOf)。
 * colors：程式碼區塊上色 (檔案檢視)。
 * 內容沒變時不重新解析 (長對話每次更新都會重畫)
 */
export const Markdown = memo(function Markdown({ source, className, linkify = false, project = null, mentions = null, paths = false, colors = false }: { source: string; className?: string; linkify?: boolean; project?: string | null; mentions?: Mentions | null; paths?: boolean; colors?: boolean }) {
  const base = useGitlabBase();
  return <div className={className ? `md ${className}` : "md"}>{renderMarkdown(source, base === null ? null : { base, path: project, chat: true }, linkify, mentions, paths, colors)}</div>;
});
