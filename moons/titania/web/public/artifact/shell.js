// Artifact 的空白頁 (docs/web/artifacts.md「隔離」)：先確認這個瀏覽器擋得住對外連線，再向 uran 的頁面要內容。
// `/` 會執行 Artifact 的 script，所以只在確認擋得住之後才用；`/static` 只顯示靜態內容。
// 頁面用到的檔案 (CSS、JS、圖片、子頁) 一起收到，放進頁面裡 (`data:`)，不另外連線。
"use strict";
(() => {
  const me = document.currentScript;
  const main = me.dataset.main;
  const own = new URL(me.src).origin;
  const fixed = location.pathname === "/static";
  const MERMAID = "mermaid@12.1.0";
  /** 子頁裡還有子頁 */
  const MAX_DEPTH = 4;
  const TYPES = {
    html: "text/html", htm: "text/html", css: "text/css", js: "text/javascript", mjs: "text/javascript", json: "application/json",
    svg: "image/svg+xml", png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp", avif: "image/avif", ico: "image/x-icon",
    woff2: "font/woff2", woff: "font/woff", ttf: "font/ttf", otf: "font/otf", mp4: "video/mp4", webm: "video/webm", mp3: "audio/mpeg", wav: "audio/wav", ogg: "audio/ogg",
  };

  const reach = (origin) => fetch(`${origin}/probe`, { cache: "no-store" }).then(() => true, () => false);
  /** Connection-Allowlist 有沒有生效：連得到自己、連不到 uran 的網域，而且版本是支援的 */
  const isolated = async () => {
    const [self, other] = await Promise.all([reach(own), reach(main)]);
    const chromium = navigator.userAgentData?.brands.find((b) => b.brand === "Chromium");
    return self && !other && Number(chromium?.version ?? 0) >= 152;
  };

  /** 一起收到的檔案：路徑 → 內容 (bytes) */
  let files = new Map();
  const text = (path) => new TextDecoder().decode(files.get(path));
  const typeOf = (path) => TYPES[path.slice(path.lastIndexOf(".") + 1).toLowerCase()] ?? "application/octet-stream";
  const JS = /\.m?js$/i;

  /** `from` 這個檔案裡寫的網址指到哪一個檔案；不是一起收到的為 null */
  const find = (from, url) => {
    if (typeof url !== "string" || /^\s*(?:$|#|[a-z][a-z0-9+.-]*:|\/\/)/i.test(url)) return null;
    try {
      const path = decodeURIComponent(new URL(url.trim(), `https://f.invalid/${from.split("/").map(encodeURIComponent).join("/")}`).pathname).slice(1);
      return files.has(path) ? path : null;
    } catch {
      return null;
    }
  };

  const data = (body, type) => {
    let s = "";
    for (let i = 0; i < body.length; i += 0x8000) s += String.fromCharCode(...body.subarray(i, i + 0x8000));
    return `data:${type};base64,${btoa(s)}`;
  };
  const made = new Map();
  /** 檔案的 `data:` 網址 */
  const dataOf = (path) => {
    if (!made.has(path)) made.set(path, data(files.get(path), typeOf(path)));
    return made.get(path);
  };

  /** CSS 裡的網址換成內容；`@import` 直接展開 */
  const css = (source, from, seen = []) =>
    source
      .replace(/@import\s+(?:url\(\s*)?(["']?)([^"')\s;]+)\1\s*\)?\s*([^;]*);/g, (all, _q, url, media) => {
        const path = find(from, url);
        if (path === null) return all;
        if (seen.includes(path)) return "";
        const inner = css(text(path), path, [...seen, path]);
        return media.trim() === "" ? inner : `@media ${media} {${inner}}`;
      })
      .replace(/url\(\s*(["']?)([^"')]+)\1\s*\)/g, (all, _q, url) => {
        const path = find(from, url);
        return path === null ? all : `url("${dataOf(path)}")`;
      });

  /** module 裡的相對路徑換成 import map 的名稱：`data:` 的 module 沒有所在的資料夾 */
  const named = (source, from) =>
    source.replace(/(\bfrom\s*|\bimport\s*\(\s*|\bimport\s*)(["'])(\.{0,2}\/[^"'\n]+)\2/g, (all, before, q, url) => {
      const path = find(from, url);
      return path === null ? all : `${before}${q}uran-file:${path}${q}`;
    });
  const moduleOf = (path) => data(new TextEncoder().encode(named(text(path), path)), "text/javascript");

  const SRC = { img: ["src"], source: ["src"], video: ["src", "poster"], audio: ["src"], track: ["src"], input: ["src"], image: ["href", "xlink:href"], use: ["href", "xlink:href"] };
  /** 一個元素用到的檔案換成內容 */
  const fill = (e, from) => {
    for (const a of SRC[e.localName] ?? []) {
      const path = find(from, e.getAttribute(a));
      if (path !== null) e.setAttribute(a, dataOf(path));
    }
    const set = e.getAttribute("srcset");
    if (set !== null && !set.includes("data:")) {
      const next = set.split(",").map((s) => {
        const [url, ...size] = s.trim().split(/\s+/);
        const path = find(from, url);
        return [path === null ? url : dataOf(path), ...size].join(" ");
      });
      if (next.join(", ") !== set) e.setAttribute("srcset", next.join(", "));
    }
    const style = e.getAttribute("style");
    if (style?.includes("url(")) {
      const next = css(style, from);
      if (next !== style) e.setAttribute("style", next);
    }
    if (e.localName === "link" && /\bstylesheet\b/i.test(e.rel)) {
      const path = find(from, e.getAttribute("href"));
      if (path === null) return;
      const s = (e.ownerDocument ?? document).createElement("style");
      s.textContent = css(text(path), path, [path]);
      if (e.media) s.media = e.media;
      e.replaceWith(s);
    }
  };

  /** 頁面用到的檔案都放進去 */
  const pack = (html, from, depth) => {
    const doc = new DOMParser().parseFromString(html, "text/html");
    // 頁面自帶的 CSP 是給單獨打開時用的：留著會擋下 uran 的 script。uran 的 CSP 在 header，頁面改不了
    for (const m of doc.querySelectorAll("meta[http-equiv]")) if (/^content-security-policy/i.test(m.httpEquiv)) m.remove();
    for (const s of doc.querySelectorAll("style")) s.textContent = css(s.textContent, from);
    for (const e of doc.querySelectorAll("*")) fill(e, from);
    for (const s of doc.querySelectorAll("script")) {
      const path = find(from, s.getAttribute("src"));
      if (path !== null) s.src = s.type === "module" ? moduleOf(path) : dataOf(path);
      else if (s.type === "module" && !s.hasAttribute("src")) s.textContent = named(s.textContent, from);
    }
    for (const f of doc.querySelectorAll("iframe[src]")) {
      const path = find(from, f.getAttribute("src"));
      if (path === null || typeOf(path) !== "text/html" || depth === MAX_DEPTH) continue;
      f.removeAttribute("src");
      f.setAttribute("srcdoc", run(pack(text(path), path, depth + 1), text(path)));
    }
    return doc;
  };

  /** 可以執行的一頁：從 jsDelivr 載入的 Mermaid 12 換成 uran 提供的，module 找得到一起收到的檔案 */
  const run = (doc, html, ...first) => {
    const cdn = new Set(html.match(/https:\/\/cdn\.jsdelivr\.net\/npm\/mermaid@12(?:\.[0-9]{1,3}){0,2}\//g) ?? []);
    const imports = Object.fromEntries([...cdn].map((u) => [u, `${own}/lib/${MERMAID}/`]));
    if (doc.querySelector("script[type=module]")) for (const path of files.keys()) if (JS.test(path)) imports[`uran-file:${path}`] = moduleOf(path);
    const map = document.createElement("script");
    map.type = "importmap";
    map.textContent = JSON.stringify({ imports });
    doc.head.prepend(map, ...first);
    // 一律用標準模式：Agent 常只給片段
    return `<!doctype html>${doc.documentElement.outerHTML}`;
  };

  /** 給 `/static`：CSP 已不執行 Agent 的 script，這裡再把會連外或執行的都拿掉。
   *  網址也拿掉：點連結時就算被 CSP 擋下，瀏覽器也可能先連過去；SVG 的動畫能把網址加回來 */
  const links = new WeakMap();
  const strip = (doc) => {
    for (const e of doc.querySelectorAll("script, link, meta, base, iframe, frame, object, embed, noscript, template, animate, set")) e.remove();
    for (const e of doc.querySelectorAll("*")) {
      for (const a of [...e.attributes]) {
        const url = /^(href|ping|action|formaction)$/i.test(a.localName) && !/^(#|data:)/i.test(a.value);
        if (url && e.localName === "a" && a.name === "href") links.set(e, a.value);
        if (url || /^on/i.test(a.name)) e.removeAttributeNode(a);
      }
      if (links.has(e)) e.setAttribute("tabindex", "0");
    }
  };

  /** 可以當成一頁打開的 (lib/artifact 的 toPage) */
  const PAGE = /\.(html?|svg|md|markdown|mmd|mermaid)$/i;
  /** 連到同一份的別頁、外部的網址：交給 uran 的頁面，這個網域自己去不了 */
  const follow = (from) => (e) => {
    if (e.defaultPrevented) return;
    const a = e.composedPath().find((x) => x.localName === "a");
    const url = a && (links.get(a) ?? a.getAttribute("href"));
    if (!url || url.startsWith("#")) return;
    const path = find(from, url);
    if (a.hasAttribute("download") && (path !== null || /^(data|blob):/i.test(url))) {
      if (path !== null) a.href = dataOf(path);
      return;
    }
    if (/^javascript:/i.test(url)) return;
    // 其他的這裡都打不開：照著走只會變成空白頁
    e.preventDefault();
    if (path !== null && PAGE.test(path)) {
      parent.postMessage({ uran: "page", path, hash: url.split("#")[1] ?? "" }, main);
    } else if (/^https?:\/\//i.test(url)) {
      parent.postMessage({ uran: "link", href: url }, main);
    }
  };

  const settle = (from) => {
    addEventListener("click", follow(from));
    // 之後才加進來的圖片等，也換成一起收到的內容
    new MutationObserver((list) => {
      for (const m of list) {
        if (m.type === "attributes") fill(m.target, from);
        else for (const n of m.addedNodes) if (n.nodeType === 1) for (const e of [n, ...n.querySelectorAll("*")]) fill(e, from);
      }
    }).observe(document, { subtree: true, childList: true, attributes: true, attributeFilter: ["src", "srcset", "href", "poster"] });
    const go = () => {
      let id = location.hash.slice(1);
      try {
        id = decodeURIComponent(id);
      } catch {
        // 照原文找
      }
      if (id !== "") document.getElementById(id)?.scrollIntoView();
    };
    if (document.readyState === "complete") go();
    else addEventListener("load", go, { once: true });
  };

  const show = ({ html, path: from, files: got }) => {
    files = new Map(got.map((f) => [f.path, f.bytes]));
    const doc = pack(html, from, 0);
    const bridge = document.createElement("script");
    bridge.src = `${own}/lib/bridge.js`;
    bridge.dataset.main = main;
    if (fixed) {
      strip(doc);
      // 直接換上清理過的內容：寫成文字再解析一次，結果可能不同，清掉的會再出現
      document.replaceChild(document.adoptNode(doc.documentElement), document.documentElement);
      document.head.prepend(bridge);
      settle(from);
      return;
    }
    // 頁面以 fetch 讀一起收到的檔案；其他的照原本的 (連不出去)
    const real = window.fetch.bind(window);
    window.fetch = (to, init) => {
      const path = find(from, typeof to === "string" ? to : to instanceof URL ? to.href : null);
      return path === null ? real(to, init) : Promise.resolve(new Response(files.get(path), { headers: { "content-type": typeOf(path) } }));
    };
    const page = run(doc, html, bridge);
    document.open();
    settle(from);
    document.write(page);
    document.close();
  };

  const wait = (e) => {
    const d = e.data;
    if (e.source !== parent || e.origin !== main || typeof d?.html !== "string" || typeof d.path !== "string" || !Array.isArray(d.files)) return;
    removeEventListener("message", wait);
    show(d);
  };
  addEventListener("message", wait);
  void Promise.resolve(fixed || isolated()).then((ok) => parent.postMessage({ uran: "ready", ok }, main));
})();
