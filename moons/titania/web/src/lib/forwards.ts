// 轉送 (Environment 容器內 listen 的 port → 主機的 127.0.0.1)

import type { ForwardView } from "../api/types";
import { formatDuration, secondsLeft } from "./usage";

/** 暫時轉送的期間上限 (分鐘)；永久轉送也帶這個值 */
export const FORWARD_MAX = 480;
/** 只轉送 1024 以上的 port */
export const forwardable = (port: number) => Number.isInteger(port) && port >= 1024 && port <= 65535;
export const forwardUrl = (port: number) => `http://127.0.0.1:${port}`;

/** 期間的文字：永久，或剩餘時間 */
export function forwardPeriod(f: Pick<ForwardView, "permanent" | "until_ms">, now: number = Date.now()): string {
  if (f.permanent || f.until_ms === null) return "永久";
  return `剩餘 ${formatDuration(secondsLeft(f.until_ms, now))}`;
}
