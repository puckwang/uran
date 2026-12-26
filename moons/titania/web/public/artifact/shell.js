// Artifact 的空白頁 (docs/web/artifacts.md「隔離」)：先確認這個瀏覽器擋得住對外連線，再向 uran 的頁面要內容。
// `/` 會執行 Artifact 的 script，所以只在確認擋得住之後才用；`/static` 只顯示靜態內容。
"use strict";
(() => {
  const me = document.currentScript;
  const main = me.dataset.main;
  const own = new URL(me.src).origin;
  const fixed = location.pathname === "/static";
  const MERMAID = "mermaid@12.1.0";

  const reach = (origin) => fetch(`${origin}/probe`, { cache: "no-store" }).then(() => true, () => false);
  /** Connection-Allowlist 有沒有生效：連得到自己、連不到 uran 的網域，而且版本是支援的 */
  const isolated = async () => {
    const [self, other] = await Promise.all([reach(own), reach(main)]);
    const chromium = navigator.userAgentData?.brands.find((b) => b.brand === "Chromium");
    return self && !other && Number(chromium?.version ?? 0) >= 152;
  };

  /** 給 `/static`：CSP 已不執行 Agent 的 script，這裡再把會連外或執行的都拿掉。
   *  網址也拿掉：點連結時就算被 CSP 擋下，瀏覽器也可能先連過去；SVG 的動畫能把網址加回來 */
  const strip = (doc) => {
    for (const e of doc.querySelectorAll("script, link, meta, base, iframe, frame, object, embed, noscript, template, animate, set")) e.remove();
    for (const e of doc.querySelectorAll("*")) {
      for (const a of [...e.attributes]) {
        const url = /^(href|ping|action|formaction)$/i.test(a.localName) && !/^(#|data:)/i.test(a.value);
        if (url || /^on/i.test(a.name)) e.removeAttributeNode(a);
      }
    }
  };

  const show = (html) => {
    const doc = new DOMParser().parseFromString(html, "text/html");
    // 頁面自帶的 CSP 是給單獨打開時用的：留著會擋下 uran 的 script。uran 的 CSP 在 header，頁面改不了
    for (const m of doc.querySelectorAll("meta[http-equiv]")) if (/^content-security-policy/i.test(m.httpEquiv)) m.remove();
    const bridge = document.createElement("script");
    bridge.src = `${own}/lib/bridge.js`;
    bridge.dataset.main = main;
    if (fixed) {
      strip(doc);
      // 直接換上清理過的內容：寫成文字再解析一次，結果可能不同，清掉的會再出現
      document.replaceChild(document.adoptNode(doc.documentElement), document.documentElement);
      document.head.prepend(bridge);
      return;
    }
    // 從 jsDelivr 載入的 Mermaid 12 換成 uran 提供的
    const cdn = new Set(html.match(/https:\/\/cdn\.jsdelivr\.net\/npm\/mermaid@12(?:\.[0-9]{1,3}){0,2}\//g) ?? []);
    const map = document.createElement("script");
    map.type = "importmap";
    map.textContent = JSON.stringify({ imports: Object.fromEntries([...cdn].map((u) => [u, `${own}/lib/${MERMAID}/`])) });
    doc.head.prepend(map, bridge);
    // 一律用標準模式：Agent 常只給片段，標註的畫面也是以標準模式重畫
    const text = `<!doctype html>${doc.documentElement.outerHTML}`;
    document.open();
    document.write(text);
    document.close();
  };

  const wait = (e) => {
    if (e.source !== parent || e.origin !== main || typeof e.data?.html !== "string") return;
    removeEventListener("message", wait);
    show(e.data.html);
  };
  addEventListener("message", wait);
  void Promise.resolve(fixed || isolated()).then((ok) => parent.postMessage({ uran: "ready", ok }, main));
})();
