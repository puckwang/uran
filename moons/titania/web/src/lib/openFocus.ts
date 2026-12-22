// 開始新對話後，焦點放到對話的輸入框 (可以直接接著打字)；觸控裝置不移，免得跳出鍵盤

let waiting: string | null = null;

/** 開始對話後換到它的頁面前記下 */
export function focusOnOpen(id: string): void {
  if (!(typeof window.matchMedia === "function" && window.matchMedia("(pointer: coarse)").matches)) waiting = id;
}

/** 這段對話是不是剛開始的 */
export const shouldFocus = (id: string): boolean => waiting === id;

/** 已放過焦點 (或已離開)：之後再開不移 */
export function focusDone(id: string): void {
  if (waiting === id) waiting = null;
}
