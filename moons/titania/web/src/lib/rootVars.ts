// :root 的 CSS 變數 (面板寬度、看板卡片的最小寬度)。
// CSP 不允許 style 屬性：寫在一個 constructable stylesheet (document.adoptedStyleSheets)，不在任何元素上產生 style 屬性。

const vars = new Map<string, string>();
let sheet: CSSStyleSheet | null = null;

/** 設定 (null 為移除) 一個 :root 的 CSS 變數；值只接受 `<整數>px` */
export function setRootVar(name: `--${string}`, px: number | null): void {
  if (px === null || !Number.isFinite(px)) vars.delete(name);
  else vars.set(name, `${Math.round(px)}px`);
  if (typeof document === "undefined" || !("adoptedStyleSheets" in document)) return;
  if (sheet === null) {
    sheet = new CSSStyleSheet();
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
  }
  const body = [...vars].map(([k, v]) => `${k}: ${v};`).join(" ");
  sheet.replaceSync(body === "" ? "" : `:root { ${body} }`);
}
