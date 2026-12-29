// 可暫停的清單共用的資料形狀 (畫面見 components/Pausing.tsx)

export interface Pausable {
  /** 訊息與清單顯示的名稱 */
  label: string;
  paused: boolean;
}

/** 選取的項目分成可以暫停的與可以恢復的 */
export function partition<T extends Pausable>(items: readonly T[]): { active: T[]; paused: T[] } {
  return { active: items.filter((x) => !x.paused), paused: items.filter((x) => x.paused) };
}
