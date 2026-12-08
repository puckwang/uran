// 看板卡片的最小寬度：欄數依視窗寬度自動計算 (CSS grid 的 auto-fill)；這個瀏覽器的偏好 (localStorage)。

import { prefStore } from "./prefs";
import { setRootVar } from "./rootVars";

export const CARD_KEY = "uran.boardCardMin";
export const CARD_MIN = 200;
export const CARD_MAX = 600;
export const CARD_STEP = 20;
export const CARD_DEFAULT = 300;

/** 存的值：CARD_MIN..=CARD_MAX、CARD_STEP 的倍數的十進位整數；其他 (含竄改、小數、空白) 用預設值 */
export function parseCardMin(raw: string | null): number {
  if (raw === null || !/^[1-9][0-9]{2}$/.test(raw)) return CARD_DEFAULT;
  const n = Number(raw);
  return n >= CARD_MIN && n <= CARD_MAX && n % CARD_STEP === 0 ? n : CARD_DEFAULT;
}

const store = prefStore<number>(CARD_KEY, parseCardMin);

/** 套用到畫面 (`--bd-card-min`) */
export function applyCardMin(px: number): void {
  setRootVar("--bd-card-min", px);
}

/** 卡片的最小寬度與設定函式 (設定時存起來並套用) */
export function useCardMin(): [number, (px: number) => void] {
  const [px, set] = store.use();
  return [px, (v: number) => set(parseCardMin(String(v)))];
}

// 完成序列的卡片 (與處理序列分開；預設較窄)
export const DONE_KEY = "uran.doneCardMin";
export const DONE_MIN = 180;
export const DONE_MAX = 480;
export const DONE_DEFAULT = 260;

export function parseDoneMin(raw: string | null): number {
  if (raw === null || !/^[1-9][0-9]{2}$/.test(raw)) return DONE_DEFAULT;
  const n = Number(raw);
  return n >= DONE_MIN && n <= DONE_MAX && n % CARD_STEP === 0 ? n : DONE_DEFAULT;
}

const doneStore = prefStore<number>(DONE_KEY, parseDoneMin);

/** 完成序列的卡片最小寬度 */
export function useDoneMin(): [number, (px: number) => void] {
  const [px, set] = doneStore.use();
  return [px, (v: number) => set(parseDoneMin(String(v)))];
}
