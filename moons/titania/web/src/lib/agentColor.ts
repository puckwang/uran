// Agent 的頭像：圖示、顏色與樣式 (agents.<名稱> 的 icon、color、icon_only)。
// 沒選顏色時由名稱決定，同一個名稱永遠同一色 (清單、對話標題、回覆、輸入框都用它來區分 Agent)。
// 顏色只是輔助：名稱一律另外以文字顯示 (色盲、螢幕閱讀器)。

/** 由名稱決定時用的色票數 (AGENT_COLORS 的前 8 個) */
export const AGENT_TONES = 8;

/** 名稱 → 色票 (FNV-1a 32-bit，UTF-8 位元組) */
export function agentTone(name: string): number {
  let h = 0x811c9dc5;
  for (const b of new TextEncoder().encode(name)) {
    h ^= b;
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h % AGENT_TONES;
}

/** 頭像的字：第一個字元 (英文轉大寫)；空字串為 ? */
export function agentInitial(name: string): string {
  const first = Array.from(name.trim())[0];
  return first === undefined ? "?" : first.toUpperCase();
}

/** 頭像可選的圖示與名稱 (與 proto 的 agents::AGENT_ICONS 相同) */
export const AGENT_ICON_LABEL = {
  bot: "機器人",
  term: "終端機",
  branch: "分支",
  shield: "盾牌",
  doc: "文件",
  globe: "地球",
  wand: "魔杖",
  chart: "圖表",
  server: "伺服器",
  key: "鑰匙",
  star: "星星",
  bolt: "閃電",
  bug: "蟲子",
  rocket: "火箭",
  book: "書",
  eye: "眼睛",
  chat: "對話",
  home: "房子",
  box: "箱子",
  sun: "太陽",
  moon: "月亮",
  tool: "扳手",
  flow: "流程",
  diamond: "菱形",
  heart: "愛心",
  flame: "火焰",
  leaf: "葉子",
  tree: "樹",
  mountain: "山",
  cloud: "雲",
  umbrella: "雨傘",
  planet: "行星",
  cat: "貓",
  paw: "腳印",
  fish: "魚",
  feather: "羽毛",
  ghost: "幽靈",
  smile: "笑臉",
  crown: "皇冠",
  gift: "禮物",
  cup: "杯子",
  music: "音符",
  headphones: "耳機",
  gamepad: "遊戲手把",
  puzzle: "拼圖",
  palette: "調色盤",
  camera: "相機",
  bulb: "燈泡",
  flask: "燒瓶",
  target: "靶心",
  compass: "指南針",
  map: "地圖",
  anchor: "船錨",
  flag: "旗子",
  mail: "信封",
  plane: "紙飛機",
} as const;
export type AgentIconName = keyof typeof AGENT_ICON_LABEL;
export const AGENT_ICONS = Object.keys(AGENT_ICON_LABEL) as AgentIconName[];

/** 頭像可選的顏色與名稱 (與 proto 的 agents::AGENT_COLORS 相同；順序為 styles/pages.css 的 .av-0 … .av-15) */
export const AGENT_COLOR_LABEL = {
  blue: "藍",
  violet: "紫",
  fuchsia: "紫紅",
  rose: "玫瑰紅",
  orange: "橘",
  amber: "琥珀",
  green: "綠",
  teal: "藍綠",
  indigo: "靛藍",
  sky: "天藍",
  cyan: "青",
  lime: "萊姆綠",
  pink: "粉紅",
  red: "紅",
  brown: "棕",
  gray: "灰",
} as const;
export type AgentColorName = keyof typeof AGENT_COLOR_LABEL;
export const AGENT_COLORS = Object.keys(AGENT_COLOR_LABEL) as AgentColorName[];

/** 頭像的設定；null 為預設 (名稱的第一個字、由名稱決定顏色) */
export interface AgentLook {
  icon: string | null;
  color: string | null;
  /** 只有圖示、沒有底色 */
  plain: boolean;
}

export const agentLook = (a: { icon?: string | null; color?: string | null; icon_only?: boolean }): AgentLook => ({ icon: a.icon ?? null, color: a.color ?? null, plain: a.icon_only ?? false });

/** 頭像的色票：選的顏色，沒選或不認得時由名稱決定 */
export function lookTone(name: string, color: string | null): number {
  const i = (AGENT_COLORS as readonly string[]).indexOf(color ?? "");
  return i < 0 ? agentTone(name) : i;
}
