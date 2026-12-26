// 放進每一個 Artifact 的 script：「留言」時讓你點頁面上的元素或選一段文字，並標出編號 (docs/web/artifacts.md「留言」)。
// Artifact 的 script 可以冒充它，所以 uran 的頁面把收到的一律當成不可信的資料。
"use strict";
(() => {
  const main = document.currentScript.dataset.main;
  const MAX_LABEL = 120;
  const MAX_TEXT = 40;
  const send = (m) => parent.postMessage(m, main);

  /** 位置的名稱：有短的文字時是 `「匯出 CSV」button.export`，圖片加上點在哪裡 */
  const label = (e, picked, x, y) => {
    const name = e.id || (e.getAttribute("class") ?? "").trim().split(/\s+/)[0];
    const tag = e.localName + (name && (e.id ? "#" : ".") + name);
    const text = (picked || e.getAttribute("aria-label") || e.getAttribute("alt") || e.textContent).replace(/\s+/g, " ").trim();
    const short = text.length > MAX_TEXT ? `${text.slice(0, MAX_TEXT)}…` : text;
    const at = picture(e) ? ` (左 ${Math.round(x * 100)}%、上 ${Math.round(y * 100)}%)` : "";
    return `${short && `「${short}」`}${picked ? "" : tag}${at}`.slice(0, MAX_LABEL).toWellFormed();
  };
  const picture = (e) => /^(img|canvas|svg|video)$/.test(e.localName);

  /** 從 html 起第幾個子元素：重新載入後找得回來 */
  const pathOf = (e) => {
    const at = [];
    for (; e.parentElement; e = e.parentElement) at.unshift([...e.parentElement.children].filter((c) => c !== host).indexOf(e));
    return at.join("/");
  };
  const elementAt = (path) => path.split("/").reduce((e, i) => (i === "" ? e : [...(e?.children ?? [])].filter((c) => c !== host)[Number(i)]), document.documentElement);

  // 畫在 shadow root：頁面的樣式不影響它
  const host = document.createElement("uran-notes");
  const root = host.attachShadow({ mode: "closed" });
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(`:host{all:initial;position:fixed;inset:0;z-index:2147483647;pointer-events:none;overflow:hidden}
i{position:absolute;box-sizing:border-box;border:2px solid #2f6feb;border-radius:4px;background:#2f6feb1f}
b{position:absolute;min-width:22px;height:22px;padding:0 6px;box-sizing:border-box;border-radius:11px;background:#2f6feb;color:#fff;font:600 12px/22px system-ui,sans-serif;text-align:center;box-shadow:0 1px 4px #0006}`);
  root.adoptedStyleSheets = [sheet];
  const box = document.createElement("i");

  let on = false;
  let over = null;
  /** 正在寫的那一則：框留著 */
  let held = null;
  let pins = [];
  let raf = 0;
  const draw = () => {
    raf = 0;
    if (!on && held === null && pins.length === 0) return host.remove();
    // 頁面換掉內容時再放回去
    if (!host.isConnected) document.documentElement?.append(host);
    const at = held ?? (on ? over : null);
    box.hidden = at === null;
    if (at !== null) {
      const r = at.getBoundingClientRect();
      Object.assign(box.style, { display: "", left: `${r.x - 2}px`, top: `${r.y - 2}px`, width: `${r.width + 4}px`, height: `${r.height + 4}px` });
    } else box.style.display = "none";
    for (const p of pins) {
      if (p.e === undefined || !p.e?.isConnected) p.e = elementAt(p.at) ?? null;
      const r = p.e?.getBoundingClientRect();
      p.mark.style.display = r && (r.width > 0 || r.height > 0) ? "" : "none";
      // 編號在左上角，不超出頁面的邊
      if (r) Object.assign(p.mark.style, { left: `${Math.max(2, Math.min(innerWidth - 26, r.x + r.width * p.x - 11))}px`, top: `${Math.max(r.y < 0 ? r.y : 2, r.y + r.height * p.y - 11)}px` });
    }
    raf = requestAnimationFrame(draw);
  };
  const wake = () => {
    if (raf === 0) draw();
  };

  const pick = (e) => {
    const target = e.composedPath()[0];
    if (!(target instanceof Element)) return;
    const sel = getSelection();
    const picked = sel && !sel.isCollapsed ? String(sel).trim() : "";
    const el = picked ? (sel.getRangeAt(0).commonAncestorContainer.parentElement ?? target) : target;
    const r = (picked ? sel.getRangeAt(0) : el).getBoundingClientRect();
    const b = el.getBoundingClientRect();
    const part = (v, from, size) => (size > 0 ? Math.max(0, Math.min(1, (v - from) / size)) : 0);
    const [x, y] = picked ? [part(r.x, b.x, b.width), part(r.y, b.y, b.height)] : picture(el) ? [part(e.clientX, b.x, b.width), part(e.clientY, b.y, b.height)] : [0, 0];
    held = el;
    send({ uran: "pick", at: pathOf(el), x, y, label: label(el, picked, x, y), left: Math.round(r.x), top: Math.round(r.y), bottom: Math.round(r.bottom) });
  };
  // 比頁面自己的先：留言時按鈕不會動作
  for (const type of ["pointerdown", "pointerup", "mousedown", "mouseup", "click", "dblclick", "submit"]) {
    addEventListener(
      type,
      (e) => {
        if (!on) return;
        e.stopImmediatePropagation();
        // 按下時不擋：才能選文字
        if (type === "click" || type === "submit" || e.target instanceof HTMLSelectElement) e.preventDefault();
        if (type === "click" && e.button === 0) pick(e);
      },
      true,
    );
  }
  addEventListener("pointermove", (e) => on && (over = e.target instanceof Element ? e.target : null), { capture: true, passive: true });
  document.documentElement.addEventListener("pointerleave", () => (over = null));
  addEventListener("keydown", (e) => e.key === "Escape" && !e.defaultPrevented && send({ uran: "esc" }));

  addEventListener("message", (e) => {
    if (e.source !== parent || e.origin !== main || typeof e.data !== "object" || e.data === null) return;
    const d = e.data;
    if (d.type === "notes") {
      on = d.on === true;
      if (d.hold !== true) held = null;
      for (const p of pins) p.mark.remove();
      pins = d.pins.map((p) => {
        const mark = document.createElement("b");
        mark.textContent = p.n;
        return { ...p, mark };
      });
      root.replaceChildren(box, ...pins.map((p) => p.mark));
      wake();
    } else if (d.type === "show") elementAt(d.at)?.scrollIntoView({ block: "center", behavior: "smooth" });
  });
  send({ uran: "notes" });
})();
