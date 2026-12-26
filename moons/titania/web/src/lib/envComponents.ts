// 環境元件 (`<種類>@<版本>`)：與 proto 的 components.rs 相同的規則，以及畫面上的版本選項

export type ComponentKind = "node" | "python" | "rust" | "dotnet" | "playwright";

export const COMPONENT_KINDS: readonly { kind: ComponentKind; label: string; example: string }[] = [
  { kind: "node", label: "Node.js", example: "26" },
  { kind: "python", label: "Python", example: "3.14" },
  { kind: "rust", label: "Rust", example: "1.100" },
  { kind: "dotnet", label: ".NET SDK", example: "10.0" },
  { kind: "playwright", label: "Playwright (Chromium)", example: "1.66" },
];

/** 每個環境的上限 (proto 的 MAX_COMPONENTS) */
export const MAX_COMPONENTS = 12;

const VERSION = /^(?:0|[1-9][0-9]{0,4})(?:\.(?:0|[1-9][0-9]{0,4})){0,2}$/;

export const validVersion = (v: string): boolean => VERSION.test(v);

export const kindOf = (component: string): string => component.split("@")[0] ?? "";
export const versionOf = (component: string): string => component.split("@")[1] ?? "";
export const kindLabel = (kind: string): string => COMPONENT_KINDS.find((k) => k.kind === kind)?.label ?? kind;
/** `Node.js 26` */
export const componentLabel = (component: string): string => `${kindLabel(kindOf(component))} ${versionOf(component)}`;

/** 可以勾選的版本：Node.js 以主版本、其他以 `x.y` 為單位，最新的幾個；Playwright 另有主版本 (跟著最新版) (`items` 為新到舊) */
export function quickVersions(kind: ComponentKind, items: readonly string[], max = 6): string[] {
  const parts = kind === "node" ? 1 : 2;
  const all = items.filter((v) => validVersion(v) && (v.split(".").length === parts || (kind === "playwright" && !v.includes("."))));
  if (kind === "playwright") all.sort((a, b) => a.split(".").length - b.split(".").length);
  // Node.js 的偶數版才有長期支援
  return (kind === "node" ? all.filter((v, i) => i === 0 || Number(v) % 2 === 0) : all).slice(0, max);
}

/** 勾選或取消一個版本；加到最後 (不改變目前的預設版本) */
export const toggleComponent = (components: readonly string[], component: string): string[] => (components.includes(component) ? components.filter((t) => t !== component) : [...components, component]);

/** 設為這一種的預設版本：移到同一種的最前面，其他的順序不變 */
export function makeDefault(components: readonly string[], component: string): string[] {
  const at = components.findIndex((t) => kindOf(t) === kindOf(component));
  const rest = components.filter((t) => t !== component);
  return at < 0 ? [...rest, component] : [...rest.slice(0, at), component, ...rest.slice(at)];
}

export const sameComponents = (a: readonly string[], b: readonly string[]): boolean => a.length === b.length && a.every((t, i) => t === b[i]);

/** 手動輸入的版本：不合格或重複時回原因 */
export function versionError(components: readonly string[], kind: ComponentKind, version: string): string | null {
  if (!validVersion(version)) return "一到三段數字，例如 26、3.14、1.100.1";
  if (components.includes(`${kind}@${version}`)) return "已在清單";
  if (components.length >= MAX_COMPONENTS) return `最多 ${MAX_COMPONENTS} 個版本`;
  return null;
}
