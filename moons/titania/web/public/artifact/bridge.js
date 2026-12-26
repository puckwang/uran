// 放進每一個 Artifact 的 script：按「標註」時回報畫面上的元素與畫面本身。
// Artifact 的 script 可以冒充它，所以 uran 的頁面把收到的一律當成不可信的資料。
"use strict";
(() => {
  const main = document.currentScript.dataset.main;
  const MAX_ELEMENTS = 1500;
  const MAX_LABEL = 120;

  /** 畫面上看得到的元素：位置、大小與名稱 (`button.export「匯出 CSV」`)。瀏覽器畫面與 Artifact 用同一份 */
  function collect(limit, chars) {
    const elements = [];
    const { innerWidth: width, innerHeight: height } = window;
    for (const e of document.body?.querySelectorAll("*") ?? []) {
      if (elements.length === limit) break;
      const r = e.getBoundingClientRect();
      if (r.width < 4 || r.height < 4 || r.bottom <= 0 || r.right <= 0 || r.top >= height || r.left >= width) continue;
      if (e.checkVisibility?.({ visibilityProperty: true }) === false) continue;
      const name = e.id || (e.getAttribute("class") ?? "").trim().split(/\s+/)[0];
      const text = (e.getAttribute("aria-label") ?? e.getAttribute("alt") ?? e.textContent).replace(/\s+/g, " ").trim();
      const label = e.localName + (name && (e.id ? "#" : ".") + name) + (text && text.length <= 60 ? `「${text}」` : "");
      elements.push({ x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height), label: label.slice(0, chars).toWellFormed() });
    }
    return { width: Math.round(width), height: Math.round(height), elements };
  }

  /** 頁面的樣式，含 script 加入的。圖片裡的根元素是 svg，所以 `:root` 改成 html */
  const styles = () =>
    [...document.styleSheets, ...document.adoptedStyleSheets]
      .filter((s) => !s.disabled)
      .map((s) => {
        const css = [...s.cssRules].map((r) => r.cssText).join("\n");
        return s.media.mediaText ? `@media ${s.media.mediaText} {${css}}` : css;
      })
      .join("\n")
      .replaceAll(":root", "html");

  /** `position: sticky` 的元素比原本的位置移了多少：暫時拿掉再量，同一個工作內還原，畫面不會閃 */
  const stuck = () => {
    const list = [...document.querySelectorAll("*")].filter((e) => getComputedStyle(e).position === "sticky");
    const from = list.map((e) => [e, e.getBoundingClientRect(), e.getAttribute("style")]);
    for (const e of list) e.style.setProperty("position", "static", "important");
    const moved = new Map(from.map(([e, r]) => [e, [r.left - e.getBoundingClientRect().left, r.top - e.getBoundingClientRect().top]]));
    for (const [e, , style] of from) style === null ? e.removeAttribute("style") : e.setAttribute("style", style);
    return moved;
  };

  /** 複製目前的內容；圖片不會有的狀態 (canvas、輸入的文字、捲動的位置) 寫進複製的那一份 */
  const copy = () => {
    const sticky = stuck();
    const root = document.documentElement.cloneNode(true);
    const [from, to] = [document.querySelectorAll("*"), root.querySelectorAll("*")];
    const boxes = [];
    from.forEach((e, i) => {
      const c = to[i - 1];
      if (c === undefined) return;
      if (e instanceof HTMLCanvasElement) {
        const img = document.createElement("img");
        for (const a of e.attributes) img.setAttribute(a.name, a.value);
        img.src = e.toDataURL();
        c.replaceWith(img);
      } else if (e instanceof HTMLInputElement) {
        if (e.type !== "password") c.setAttribute("value", e.value);
        c.toggleAttribute("checked", e.checked);
      } else if (e instanceof HTMLTextAreaElement) c.textContent = e.value;
      else if (e instanceof HTMLOptionElement) c.toggleAttribute("selected", e.selected);
      const style = getComputedStyle(e);
      if (sticky.has(e)) {
        const [x, y] = sticky.get(e);
        for (const [k, v] of Object.entries({ position: "relative", inset: "auto", left: `${x}px`, top: `${y}px` })) c.style.setProperty(k, v, "important");
      }
      if (style.position === "fixed" && (scrollX || scrollY)) c.style.translate = `${scrollX}px ${scrollY}px`;
      if (e !== document.scrollingElement && e !== document.body && (e.scrollTop || e.scrollLeft)) {
        const to = `${-e.scrollLeft}px ${-e.scrollTop}px`;
        // 文字與行內元素不能位移：整個包起來。其他的逐個移，不改變排版
        if ([...e.childNodes].some((n) => (n.nodeType === 3 ? n.data.trim() !== "" : n.nodeType === 1 && getComputedStyle(n).display === "inline"))) {
          boxes.push([c, to]);
        } else for (const child of c.children) child.style.translate = to;
      }
    });
    for (const [c, to] of boxes) {
      const box = document.createElement("div");
      box.style.translate = to;
      box.append(...c.childNodes);
      c.append(box);
    }
    for (const e of root.querySelectorAll("script, style, link, noscript")) e.remove();
    const css = document.createElement("style");
    css.textContent = styles();
    root.querySelector("head")?.append(css);
    root.setAttribute("xmlns", "http://www.w3.org/1999/xhtml");
    return new XMLSerializer().serializeToString(root);
  };

  /** 把頁面重畫成 PNG；畫不出來時為 null */
  const picture = async () => {
    const [w, h] = [innerWidth, innerHeight];
    const scale = Math.min(2, devicePixelRatio, 4096 / Math.max(w, h));
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}"><foreignObject x="${-scrollX}" y="${-scrollY}" width="${document.documentElement.clientWidth}" height="${document.documentElement.scrollHeight}">${copy()}</foreignObject></svg>`;
    const img = new Image();
    img.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
    await img.decode();
    const canvas = document.createElement("canvas");
    canvas.width = Math.round(w * scale);
    canvas.height = Math.round(h * scale);
    const g = canvas.getContext("2d");
    const back = [document.body, document.documentElement].map((e) => getComputedStyle(e).backgroundColor).find((c) => c !== "rgba(0, 0, 0, 0)");
    g.fillStyle = back ?? (matchMedia("(prefers-color-scheme: dark)").matches && getComputedStyle(document.documentElement).colorScheme.includes("dark") ? "#121212" : "#fff");
    g.fillRect(0, 0, canvas.width, canvas.height);
    g.drawImage(img, 0, 0, canvas.width, canvas.height);
    const blob = await new Promise((done) => canvas.toBlob(done, "image/png"));
    return blob && (await blob.arrayBuffer());
  };

  addEventListener("message", async (e) => {
    if (e.source !== parent || e.origin !== main || e.data !== "mark") return;
    const list = collect(MAX_ELEMENTS, MAX_LABEL);
    const image = await picture().catch(() => null);
    parent.postMessage({ uran: "marked", list, image }, main);
  });
})();
