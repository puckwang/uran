// Artifact (docs/web/artifacts.md)：內容換成一頁 HTML，放進另一個網域的 iframe。那個網域的訊息一律不可信。

import MarkdownIt from "markdown-it";
import type { ArtifactKind, ArtifactPart, ArtifactView, ElementList } from "../api/types";
import { api } from "../api/client";
import { base64 } from "./base64";
import { fixCjk } from "./markdown";
import { query } from "./format";
import { clean } from "./text";

const HOST = "uran-artifact.localhost";
/** iframe 的權限：沒有 allow-same-origin (碰不到 uran 與彼此)、allow-popups、allow-top-navigation */
export const SANDBOX = "allow-scripts allow-downloads allow-modals";
/** 這麼久沒有回應就是連不上 */
export const READY_MS = 10_000;
/** 等頁面回報元素與畫面 */
export const MARK_MS = 6_000;

/** Artifact 的網域：同一個 port */
export const artifactOrigin = (at: { protocol: string; port: string } = location): string => `${at.protocol}//${HOST}${at.port === "" ? "" : `:${at.port}`}`;

export const KIND_LABEL: Record<ArtifactKind, string> = { html: "HTML", svg: "SVG", markdown: "Markdown", mermaid: "Mermaid" };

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

/** 要放進 iframe 的一頁。HTML 原樣；其他加上外框，有 Mermaid 時加上畫圖的 script */
export function toPage(kind: ArtifactKind, text: string): string {
  if (kind === "html") return text;
  const body = kind === "svg" ? text : kind === "mermaid" ? diagram(text) : md.render(text);
  return `<!doctype html><html><head><meta charset="utf-8"><style>${STYLE}</style></head><body><main>${body}</main>${body.includes('<pre class="mermaid">') ? RENDER : ""}</body></html>`;
}

/** 讀出一版的全部內容；已刪除時為 null */
export async function readArtifact(id: string, version: number, signal: AbortSignal): Promise<Uint8Array | null> {
  const parts: Uint8Array[] = [];
  for (let part = 0, total = 1; part < total; part++) {
    const r = await api<ArtifactPart>(`/api/chats/artifact${query({ id, version, part })}`, { signal });
    if (r.parts === 0) return null;
    total = r.parts;
    parts.push(Uint8Array.from(atob(r.data), (c) => c.charCodeAt(0)));
  }
  const all = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) {
    all.set(p, at);
    at += p.length;
  }
  return all;
}

const int = (v: unknown, max: number): v is number => Number.isInteger(v) && Math.abs(v as number) <= max;

/** iframe 回報的元素：格式不對的不要 */
export function checkElements(v: unknown): ElementList | null {
  const l = v as Partial<ElementList> | null;
  if (typeof l !== "object" || l === null || !int(l.width, 10_000) || !int(l.height, 10_000) || !Array.isArray(l.elements)) return null;
  const elements = l.elements
    .slice(0, 1500)
    .filter((e) => typeof e === "object" && e !== null && int(e.x, 1e6) && int(e.y, 1e6) && int(e.w, 1e6) && int(e.h, 1e6) && typeof e.label === "string")
    .map((e) => ({ x: e.x, y: e.y, w: e.w, h: e.h, label: e.label.slice(0, 120) }));
  return { width: l.width, height: l.height, elements };
}

const PNG = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
/** iframe 回報的畫面：只收 PNG */
export function checkPicture(v: unknown): string | null {
  if (!(v instanceof ArrayBuffer) || v.byteLength > 32 * 1024 * 1024) return null;
  const bytes = new Uint8Array(v);
  return PNG.every((b, i) => bytes[i] === b) ? `data:image/png;base64,${base64(bytes)}` : null;
}

/** 顯示哪一份、哪一版。version 為 null 時是最新的，id 為 null 時是最近更新的 */
export function pickArtifact(list: readonly ArtifactView[], id: string | null, version: number | null): { artifact: ArtifactView; version: number } | null {
  const artifact = id === null ? list[0] : list.find((a) => a.id === id);
  const latest = artifact?.versions[0]?.version;
  if (artifact === undefined || latest === undefined) return null;
  return { artifact, version: version ?? latest };
}

/** 名稱相同的加上檔名，分得出是哪一份 */
export function artifactOptions(list: readonly ArtifactView[]): { value: string; label: string }[] {
  return list.map((a) => {
    const [title, name] = [clean(a.title), clean(a.name)];
    return { value: a.id, label: title === name || !list.some((b) => b !== a && clean(b.title) === title) ? title : `${title} (${name})` };
  });
}
