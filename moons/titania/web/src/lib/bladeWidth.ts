// 右側面板的寬度：預設為主內容區的 55%；拖曳 (或鍵盤) 調整後存在 localStorage。
// CSP 不允許 style 屬性：寬度寫在一個 constructable stylesheet (document.adoptedStyleSheets) 的 `--blade-w`，
// 不在任何元素上產生 style 屬性；CSS 再以 clamp() 限制在最小值、75% 與「清單至少 360px」之間。

import { loadPref, savePref } from "./prefs";

export const BLADE_KEY = "uran.bladeWidth";
export const BLADE_MIN = 420;
/** 清單至少留下的寬度 */
export const LIST_MIN = 360;
export const BLADE_MAX_RATIO = 0.75;
export const BLADE_DEFAULT_RATIO = 0.55;
/** 鍵盤每次調整的寬度 */
export const BLADE_STEP = 32;

/** 存的值：BLADE_MIN..=8000 的整數 (px)；其他一律當作沒有 (用預設值) */
export function parseBladeWidth(raw: string | null): number | null {
  if (raw === null || !/^[0-9]{3,4}$/.test(raw)) return null;
  const n = Number(raw);
  return n >= BLADE_MIN && n <= 8000 ? n : null;
}

/** 容器寬度為 total 時面板的最大寬度 (不小於最小值) */
export function bladeMax(total: number): number {
  return Math.max(BLADE_MIN, Math.floor(Math.min(total * BLADE_MAX_RATIO, total - LIST_MIN)));
}

/** 限制在 BLADE_MIN..=bladeMax(total) */
export function clampBlade(px: number, total: number): number {
  return Math.round(Math.min(Math.max(px, BLADE_MIN), bladeMax(total)));
}

/** 預設寬度 (55%，同樣受限制) */
export function bladeDefault(total: number): number {
  return clampBlade(total * BLADE_DEFAULT_RATIO, total);
}

let sheet: CSSStyleSheet | null = null;

function apply(px: number | null) {
  if (typeof document === "undefined" || !("adoptedStyleSheets" in document)) return;
  if (sheet === null) {
    sheet = new CSSStyleSheet();
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
  }
  sheet.replaceSync(px === null ? "" : `:root { --blade-w: ${Math.round(px)}px; }`);
}

/** 目前存的寬度 (沒有時 null)；同時套用到畫面 */
export function loadBladeWidth(): number | null {
  const px = parseBladeWidth(loadPref(BLADE_KEY));
  apply(px);
  return px;
}

/** 調整寬度：套用並存起來；null 時回到預設值 */
export function setBladeWidth(px: number | null, persist = true) {
  apply(px);
  if (persist) savePref(BLADE_KEY, px === null ? "" : String(Math.round(px)));
}
