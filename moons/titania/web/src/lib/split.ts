// 可拖曳的分割 (components/Splitter)：大小 (px) 的範圍、存檔的格式與鍵盤操作

export interface SplitRange {
  min: number;
  max: number;
  /** 沒調過，或連點分隔線兩下時 */
  initial: number;
}

/** 鍵盤一步 */
export const SPLIT_STEP = 16;

/** 限制在範圍內並取整數；不是有限數字時用預設值 */
export function clampSize(n: number, r: SplitRange): number {
  if (!Number.isFinite(n)) return r.initial;
  return Math.min(r.max, Math.max(r.min, Math.round(n)));
}

/** localStorage 的值：只認十進位整數，其餘用預設值 */
export function parseSize(raw: string | null, r: SplitRange): number {
  if (raw === null || !/^[0-9]{1,4}$/.test(raw)) return r.initial;
  return clampSize(Number(raw), r);
}

/** 分隔線的方向：`x` 左右分割、`y` 上下分割；`grow` 為往右 (下) 拖時變大 (1) 或變小 (-1) */
export type Axis = "x" | "y";
export type Grow = 1 | -1;

/** 鍵盤：方向鍵把分隔線移一步，Home 最小、End 最大；其他鍵回 null */
export function stepSize(size: number, key: string, axis: Axis, grow: Grow, r: SplitRange): number | null {
  if (key === "Home") return r.min;
  if (key === "End") return r.max;
  const [back, forward] = axis === "x" ? ["ArrowLeft", "ArrowRight"] : ["ArrowUp", "ArrowDown"];
  const by = key === forward ? grow : key === back ? -grow : 0;
  return by === 0 ? null : clampSize(size + by * SPLIT_STEP, r);
}
