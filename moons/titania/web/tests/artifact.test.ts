import { expect, test } from "vitest";
// @ts-expect-error 沒有 @types/node
import { readFileSync } from "node:fs";
import type { ArtifactView } from "../src/api/types";
import { artifactOptions, artifactOrigin, checkElements, checkPicture, pickArtifact, SANDBOX, toPage } from "../src/lib/artifact";
import { parseSite, siteOf } from "../src/lib/browserView";
import { shownItem, type Item } from "../src/lib/chat";

const read = (path: string): string => readFileSync(new URL(path, import.meta.url), "utf8") as string;

test("iframe 不能碰 uran 的頁面、開新視窗、換掉整頁；與 titania 的 CSP 相同", () => {
  expect(SANDBOX.split(" ").sort()).toEqual(["allow-downloads", "allow-modals", "allow-scripts"]);
  expect(read("../../src/artifact.rs")).toContain(`"sandbox ${SANDBOX};`);
  expect(artifactOrigin({ protocol: "https:", port: "1782" })).toBe("https://uran-artifact.localhost:1782");
  expect(artifactOrigin({ protocol: "https:", port: "" })).toBe("https://uran-artifact.localhost");
});

test("瀏覽器畫面與 Artifact 用同一份收集元素的程式", () => {
  const collect = (src: string) => {
    const from = src.slice(src.indexOf("function collect("));
    const lines = from.split("\n");
    const indent = /( *)function collect\(/.exec(src)![1]!;
    const end = lines.findIndex((l, i) => i > 0 && l === `${indent}}`);
    return lines.slice(0, end + 1).map((l) => l.trim()).join("\n");
  };
  const a = collect(read("../public/artifact/bridge.js"));
  expect(a.length).toBeGreaterThan(500);
  expect(collect(read("../../../../runtime/agent/browser-view.cjs"))).toBe(a);
});

test("各種內容換成一頁 HTML；Mermaid 的原始碼不會變成標籤", () => {
  expect(toPage("html", "<b>1</b>")).toBe("<b>1</b>");
  const m = toPage("mermaid", "graph LR\nA[<img src=x onerror=alert(1)>]");
  expect(m).toContain('<pre class="mermaid">graph LR\nA[&lt;img src=x onerror=alert(1)&gt;]</pre>');
  expect(toPage("markdown", "# 標題\n\n```mermaid\nA-->B\n```")).toContain('<pre class="mermaid">A--&gt;B\n</pre>');
  expect(toPage("svg", "<svg></svg>")).toContain("<svg></svg>");
});

test("iframe 回報的內容不合格式就不用", () => {
  const e = { x: 1, y: 2, w: 30, h: 40, label: "h1" };
  const ok = { width: 800, height: 600, elements: [e] };
  expect(checkElements({ ...ok, more: 1 })).toEqual(ok);
  expect(checkElements({ ...ok, elements: [e, null, { ...e, x: "1" }, { ...e, w: NaN }, { ...e, label: 3 }] })).toEqual(ok);
  expect(checkElements({ ...ok, elements: [{ ...e, label: "x".repeat(999) }] })!.elements[0]!.label).toHaveLength(120);
  expect(checkElements({ ...ok, elements: Array(5000).fill(e) })!.elements).toHaveLength(1500);
  for (const bad of [null, "x", {}, { ...ok, width: 1e9 }, { ...ok, elements: {} }]) expect(checkElements(bad)).toBeNull();
  const png = Uint8Array.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1]);
  expect(checkPicture(png.buffer)).toBe("data:image/png;base64,iVBORw0KGgoB");
  for (const bad of [null, "data:image/png;base64,AA", new Uint8Array([60, 115]).buffer, png]) expect(checkPicture(bad)).toBeNull();
});

test("選哪一份、哪一版", () => {
  const view = (id: string, title: string, ...v: number[]): ArtifactView => ({ id, title, name: `${id}.html`, kind: "html", versions: v.map((version) => ({ version, bytes: 1, created_ms: 1 })) });
  const list = [view("b", "報告", 3, 2), view("a", "報告", 1), view("c", "圖", 1)];
  expect(pickArtifact([], null, null)).toBeNull();
  expect(pickArtifact(list, null, null)).toMatchObject({ artifact: { id: "b" }, version: 3 });
  expect(pickArtifact(list, "b", 2)).toMatchObject({ version: 2 });
  expect(pickArtifact(list, "x", null)).toBeNull();
  expect(artifactOptions(list).map((o) => o.label)).toEqual(["報告 (b.html)", "報告 (a.html)", "圖"]);
});

const ID = "a0000000-0000-4000-8000-000000000001";
const tool = (name: string, text: string, error = false): Item => ({ kind: "tool", seq: 1, tool: `mcp__uran__${name}`, summary: "", input: "{}", inputTruncated: false, result: { text, error, truncated: false } }) as unknown as Item;

test("對話中的卡片：結果要合格式", () => {
  const art = { artifact: ID, version: 2, title: "報告" };
  expect(shownItem(tool("show_artifact", JSON.stringify(art)))).toEqual({ kind: "artifact", id: ID, version: 2, title: "報告" });
  expect(shownItem(tool("show_artifact", `artifact: ${ID}\nversion: 2\ntitle: 報告`))).toEqual({ kind: "artifact", id: ID, version: 2, title: "報告" });
  expect(shownItem(tool("show_site", '{"site":"5173/orders"}'))).toEqual({ kind: "site", site: "5173/orders" });
  for (const bad of [tool("show_artifact", JSON.stringify(art), true), tool("show_artifact", JSON.stringify({ ...art, artifact: `../${ID}` })), tool("show_artifact", JSON.stringify({ ...art, version: 0 })), tool("show_site", '{"site":"evil.example/"}'), tool("show_site", '{"site":"http://localhost:5173"}'), tool("read_thread", JSON.stringify(art))]) expect(shownItem(bad)).toBeNull();
});

test("專案網站的網址只能是容器的 localhost", () => {
  expect([parseSite(" 5173 "), parseSite("localhost:5173/a?b=1#c"), parseSite("http://localhost:80/")]).toEqual(["5173", "5173/a?b=1#c", "80/"]);
  expect(parseSite("5173/訂單")).toBe(`5173/${encodeURIComponent("訂單")}`);
  for (const bad of ["", "0", "05173", "65536", "example.com", "5173.evil.example", "5173@evil.example/", "5173/a b", "5173/\\\\evil", "http://127.0.0.1:5173", "//evil.example", `5173/${"a".repeat(1000)}`]) expect(parseSite(bad)).toBeNull();
  expect([siteOf("http://localhost:5173/a"), siteOf("http://localhost/a"), siteOf("http://localhost.evil.example:1/"), siteOf("https://localhost:5173/"), siteOf("about:blank")]).toEqual(["5173/a", "80/a", null, null, null]);
});

test("Mermaid 的版本：image、空白頁與 .mmd 的頁面相同", () => {
  const version = /MERMAID_VERSION=(\S+)/.exec(read("../../Containerfile"))![1]!;
  expect(read("../public/artifact/shell.js")).toContain(`"mermaid@${version}"`);
  expect(toPage("mermaid", "")).toContain(`/npm/mermaid@${version}/dist/mermaid.esm.min.mjs`);
});
