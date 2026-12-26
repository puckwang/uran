// Artifact (docs/web/artifacts.md)：內容換成一頁 HTML，放進另一個網域的 iframe。那個網域的訊息一律不可信。

import MarkdownIt from "markdown-it";
import type { ArtifactKind, ArtifactPart } from "../api/types";
import { fixCjk } from "./cjk";
import { query } from "./format";

const HOST = "uran-artifact.localhost";
/** iframe 的權限：沒有 allow-same-origin (碰不到 uran 與彼此)、allow-popups、allow-top-navigation */
export const SANDBOX = "allow-scripts allow-downloads allow-modals";
/** 這麼久沒有回應就是連不上 */
export const READY_MS = 10_000;

/** Artifact 的網域：同一個 port */
export const artifactOrigin = (at: { protocol: string; port: string } = location): string => `${at.protocol}//${HOST}${at.port === "" ? "" : `:${at.port}`}`;

export const KIND_LABEL: Record<ArtifactKind, string> = { html: "HTML", svg: "SVG", markdown: "Markdown", mermaid: "Mermaid", image: "圖片" };

/** 對話中的連結：`artifact:<編號>@<版本>#<位置>`，打不開的是 `artifact:!<原因>` (都由 core 換好) */
export type ArtifactLink = { id: string; version: number; hash: string } | { problem: string };
export function parseArtifactLink(href: string | null): ArtifactLink | null {
  const bad = /^artifact:!([a-z]{1,20})(?:#.*)?$/.exec(href ?? "");
  if (bad) return { problem: bad[1]! };
  const m = /^artifact:([0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})@([1-9][0-9]{0,8})(?:#(.{1,600}))?$/.exec(href ?? "");
  return m ? { id: m[1]!, version: Number(m[2]), hash: m[3] ?? "" } : null;
}

const WHY: Readonly<Record<string, string>> = {
  missing: "找不到這個檔案，或不在 Agent 的資料夾裡",
  kind: "這種檔案不能在這裡打開",
  refused: "這個檔案可能含有機密",
  large: "連同用到的檔案超過 16 MiB",
  text: "不是文字檔",
  many: "這段對話的 Artifact 已達上限",
  full: "存放 Artifact 的空間滿了，封存用不到的對話後會清出來",
  failed: "存不了，原因在 uran logs daemon",
  stopped: "Agent 的容器沒有在執行",
};
export const problemText = (code: string): string => WHY[code] ?? "打不開";

/** 一版的內容。第一個是主檔；路徑相對於它的資料夾 */
export interface Bundle {
  files: readonly { path: string; bytes: Uint8Array<ArrayBuffer> }[];
  /** 各張圖片的說明 */
  labels: readonly string[];
}

/** 第一行是 JSON (`files`：路徑與大小；`labels`)，後面依序接各檔的內容；格式不對時為 null */
export function parseBundle(body: Uint8Array): Bundle | null {
  const end = body.indexOf(10);
  if (end < 0) return null;
  try {
    const head = JSON.parse(new TextDecoder().decode(body.subarray(0, end))) as { files?: { path?: unknown; bytes?: unknown }[]; labels?: unknown };
    let at = end + 1;
    const files = (head.files ?? []).map((f) => {
      if (typeof f.path !== "string" || !Number.isSafeInteger(f.bytes) || (f.bytes as number) < 0) throw new Error();
      const from = at;
      at += f.bytes as number;
      return { path: f.path, bytes: new Uint8Array(body.subarray(from, at)) };
    });
    if (files.length === 0 || at !== body.length) return null;
    return { files, labels: Array.isArray(head.labels) ? head.labels.map(String) : [] };
  } catch {
    return null;
  }
}

const escape = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);
const diagram = (source: string) => `<pre class="mermaid">${escape(source)}</pre>`;

// 內容在隔離的網域，可以有 HTML
const md = fixCjk(new MarkdownIt({ html: true, linkify: true }));
const fence = md.renderer.rules.fence!;
md.renderer.rules.fence = (tokens, i, ...rest) => {
  const t = tokens[i]!;
  return t.info.trim().split(/\s/)[0] === "mermaid" ? diagram(t.content) : fence(tokens, i, ...rest);
};

const STYLE = `:root{color-scheme:light dark}
body{margin:0;padding:24px;font:15px/1.7 system-ui,sans-serif;overflow-wrap:anywhere}
main{max-width:860px;margin:0 auto}
pre,code{font-family:ui-monospace,monospace;font-size:13px}
pre{padding:12px;overflow:auto;border:1px solid #8884;border-radius:6px}
pre.mermaid{border:0;padding:0;text-align:center}
table{border-collapse:collapse}th,td{padding:4px 10px;border:1px solid #8886}
blockquote{margin:0;padding-left:12px;border-left:3px solid #8886}
img,svg{max-width:100%;height:auto}`;
const RENDER = `<script type="module">
import mermaid from "https://cdn.jsdelivr.net/npm/mermaid@12.1.0/dist/mermaid.esm.min.mjs";
mermaid.initialize({ startOnLoad: false, theme: matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "default" });
await mermaid.run();
</script>`;

const IMAGES = `:root{color-scheme:light dark}
body{margin:0;padding:16px;font:14px/1.6 system-ui,sans-serif}
nav{display:flex;gap:4px;justify-content:center;margin:0 0 12px}
nav button{padding:4px 14px;border:1px solid #8886;border-radius:6px;background:none;color:inherit;font:inherit;cursor:pointer}
nav button[aria-pressed=true]{border-color:#2f6feb;background:#2f6feb22}
.row{display:grid;gap:16px;grid-template-columns:repeat(auto-fit,minmax(min(100%,320px),1fr));align-items:start}
figure{margin:0;min-width:0;text-align:center}
figcaption{margin:0 0 6px;font-weight:600;overflow-wrap:anywhere}
img{display:block;max-width:100%;height:auto;margin:0 auto}
.drag{position:relative;max-width:max-content;margin:0 auto}
.drag img{width:100%}
.drag .over{position:absolute;inset:0;clip-path:inset(0 calc(100% - var(--at)) 0 0)}
.drag .line{position:absolute;inset:0 auto 0 var(--at);width:2px;background:#2f6feb;pointer-events:none}
.drag input{position:absolute;inset:0;width:100%;height:100%;margin:0;opacity:0;cursor:ew-resize}
.drag .line::after{content:"";position:absolute;top:50%;left:50%;width:28px;height:28px;border-radius:50%;background:#2f6feb;transform:translate(-50%,-50%)}
.drag:has(input:focus-visible){outline:2px solid #2f6feb;outline-offset:2px}
.ends{display:flex;justify-content:space-between;gap:12px;font-weight:600}
[hidden]{display:none!important}`;
/** 兩張圖：並排，或拖曳分隔線對照 */
const COMPARE = `<script>
{
  const [row, both] = [document.querySelector(".row"), document.querySelector(".both")];
  const show = (drag) => {
    row.hidden = drag;
    both.hidden = !drag;
    document.querySelectorAll("nav button").forEach((b, i) => b.setAttribute("aria-pressed", String((i === 1) === drag)));
  };
  document.querySelectorAll("nav button").forEach((b, i) => b.addEventListener("click", () => show(i === 1)));
  const box = document.querySelector(".drag");
  box.querySelector("input").addEventListener("input", (e) => box.style.setProperty("--at", e.target.value + "%"));
  document.querySelector("nav").hidden = false;
}
</script>`;

/** 圖片：一張照原樣，多張並排；剛好兩張時可以拖曳對照 */
function imagesPage(b: Bundle): string {
  const src = (i: number) => `/${b.files[i]!.path.split("/").map(encodeURIComponent).join("/")}`;
  const label = (i: number) => escape(b.labels[i] ?? "");
  const all = b.files.map((_, i) => `<figure>${label(i) && `<figcaption>${label(i)}</figcaption>`}<img src="${src(i)}" alt="${label(i) || `第 ${i + 1} 張`}"></figure>`);
  const two =
    b.files.length !== 2
      ? ""
      : `<div class="both" hidden><div class="ends"><span>${label(0) || "前"}</span><span>${label(1) || "後"}</span></div><div class="drag" style="--at:50%"><img src="${src(1)}" alt=""><img class="over" src="${src(0)}" alt=""><span class="line"></span><input type="range" min="0" max="100" value="50" aria-label="對照的位置"></div></div>`;
  return `<!doctype html><html><head><meta charset="utf-8"><style>${IMAGES}</style></head><body>${two && `<nav hidden><button type="button" aria-pressed="true">並排</button><button type="button" aria-pressed="false">拖曳對照</button></nav>`}<div class="row">${all.join("")}</div>${two}${two && COMPARE}</body></html>`;
}

/** 同一份裡的別頁依副檔名 (shell.js 的 PAGE 只交出這些) */
const kindOf = (path: string): ArtifactKind => (/\.(md|markdown)$/i.test(path) ? "markdown" : /\.(mmd|mermaid)$/i.test(path) ? "mermaid" : /\.svg$/i.test(path) ? "svg" : "html");

/** 要放進 iframe 的一頁 (`page`：同一份裡的別頁)。HTML 原樣；其他加上外框，有 Mermaid 時加上畫圖的 script */
export function toPage(kind: ArtifactKind, b: Bundle, page: string = b.files[0]!.path): string {
  if (kind === "image") return imagesPage(b);
  const text = new TextDecoder().decode((b.files.find((f) => f.path === page) ?? b.files[0]!).bytes);
  if (page !== b.files[0]!.path) kind = kindOf(page);
  if (kind === "html") return text;
  const body = kind === "svg" ? text : kind === "mermaid" ? diagram(text) : md.render(text);
  return `<!doctype html><html><head><meta charset="utf-8"><style>${STYLE}</style></head><body><main>${body}</main>${body.includes('<pre class="mermaid">') ? RENDER : ""}</body></html>`;
}

/** 讀出一版的全部內容；已刪除時為 null */
export async function readArtifact(api: <T>(path: string, o: { signal: AbortSignal }) => Promise<T>, id: string, version: number, signal: AbortSignal): Promise<Uint8Array | null> {
  const parts: Uint8Array[] = [];
  for (let part = 0, total = 1; part < total; part++) {
    const r = await api<ArtifactPart>(`/api/chats/artifact${query({ id, version, part })}`, { signal });
    if (r.parts === 0) return null;
    total = r.parts;
    parts.push(Uint8Array.from(atob(r.data), (c) => c.charCodeAt(0)));
  }
  return joined(parts);
}

function joined(parts: readonly Uint8Array[]): Uint8Array<ArrayBuffer> {
  const all = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) {
    all.set(p, at);
    at += p.length;
  }
  return all;
}

/** 在頁面上點的位置 */
export interface Place {
  /** 元素 (從 html 起第幾個子元素) 與在它裡面的位置 (0～1) */
  at: string;
  x: number;
  y: number;
  label: string;
}

/** iframe 傳來的 */
export type FrameMessage = { type: "pick"; place: Place; left: number; top: number; bottom: number } | { type: "page"; path: string; hash: string } | { type: "link"; href: string } | { type: "notes" } | { type: "esc" };

const text = (v: unknown, max: number): v is string => typeof v === "string" && v.length <= max;
const num = (v: unknown, max: number): v is number => typeof v === "number" && Number.isFinite(v) && Math.abs(v) <= max;
// 換行、控制字元與改變文字方向的字元：送給 Agent 的文字裡不能假裝成別的段落
const plain = (s: string): string => s.replace(/[\p{Cc}\p{Cf}\u2028\u2029]/gu, " ").replace(/\s+/g, " ").trim();

/** iframe 的訊息可能是 Artifact 自己寫的：格式不對就不用 */
export function checkMessage(v: unknown): FrameMessage | null {
  const d = v as Record<string, unknown> | null;
  if (typeof d !== "object" || d === null) return null;
  switch (d.uran) {
    case "notes":
    case "esc":
      return { type: d.uran };
    case "pick": {
      const { at, x, y, label, left, top, bottom } = d;
      if (!text(at, 400) || !/^(\d+(\/\d+)*)?$/.test(at) || !num(x, 1) || !num(y, 1) || x < 0 || y < 0 || !text(label, 200) || !num(left, 1e6) || !num(top, 1e6) || !num(bottom, 1e6)) return null;
      return { type: "pick", place: { at, x, y, label: plain(label).slice(0, 120) || "頁面" }, left, top, bottom };
    }
    case "page":
      return text(d.path, 1100) && text(d.hash, 600) ? { type: "page", path: d.path, hash: d.hash } : null;
    case "link": {
      if (!text(d.href, 4000)) return null;
      try {
        const u = new URL(d.href);
        // 帳號寫在網址裡的容易看錯主機
        return /^https?:$/.test(u.protocol) && u.username === "" && u.password === "" ? { type: "link", href: u.href } : null;
      } catch {
        return null;
      }
    }
    default:
      return null;
  }
}

const CRC = Uint32Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c;
});
const crc32 = (b: Uint8Array): number => ~b.reduce((c, x) => CRC[(c ^ x) & 255]! ^ (c >>> 8), -1) >>> 0;

/** 好幾個檔案打包成 zip (不壓縮) */
export function zip(files: Bundle["files"]): Uint8Array<ArrayBuffer> {
  const le = (...v: [size: 2 | 4, n: number][]) => Uint8Array.from(v.flatMap(([size, n]) => Array.from({ length: size }, (_, i) => (n >>> (8 * i)) & 255)));
  const [body, list]: [Uint8Array[], Uint8Array[]] = [[], []];
  let at = 0;
  for (const f of files) {
    const name = new TextEncoder().encode(f.path);
    // 檔名是 UTF-8；日期固定為 1980-01-01
    const same = le([2, 20], [2, 0x800], [2, 0], [2, 0], [2, 0x21], [4, crc32(f.bytes)], [4, f.bytes.length], [4, f.bytes.length], [2, name.length], [2, 0]);
    body.push(le([4, 0x04034b50]), same, name, f.bytes);
    list.push(le([4, 0x02014b50], [2, 20]), same, le([2, 0], [2, 0], [2, 0], [4, 0], [4, at]), name);
    at += 4 + same.length + name.length + f.bytes.length;
  }
  const size = list.reduce((n, p) => n + p.length, 0);
  return joined([...body, ...list, le([4, 0x06054b50], [2, 0], [2, 0], [2, files.length], [2, files.length], [4, size], [4, at], [2, 0])]);
}
