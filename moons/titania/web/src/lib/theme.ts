// 主題：淺色、深色、系統 (跟隨 prefers-color-scheme)；選單樣式與 Puck ToolBox 2 一致。
// 只以 JS 設定 <html data-theme> (CSP 不允許 inline style)；系統模式時移除屬性，由 CSS 的 media query 決定。

import { prefStore } from "./prefs";

export type Theme = "system" | "light" | "dark";

export const THEMES: readonly { value: Theme; label: string }[] = [
  { value: "light", label: "淺色" },
  { value: "dark", label: "深色" },
  { value: "system", label: "系統" },
];

/** 存放的值：完全相等才採用，其他 (含大小寫不同) 一律為系統 */
export function parseTheme(raw: string | null): Theme {
  return raw === "light" || raw === "dark" ? raw : "system";
}

export function applyTheme(theme: Theme, root: Element = document.documentElement): void {
  if (theme === "system") root.removeAttribute("data-theme");
  else root.setAttribute("data-theme", theme);
}

const store = prefStore<Theme>("uran.theme", parseTheme);

/** 頁面初次載入：在 render 之前套用 (避免閃爍) */
export function initTheme(): void {
  applyTheme(store.get());
}

export function useTheme(): [Theme, (t: Theme) => void] {
  const [theme, set] = store.use();
  return [
    theme,
    (t: Theme) => {
      applyTheme(t);
      set(t);
    },
  ];
}
