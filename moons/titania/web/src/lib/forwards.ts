// 轉送 (Environment 容器內 listen 的 port → 主機的 127.0.0.1)

import type { ForwardStop, ForwardView } from "../api/types";
import { formatDuration, secondsLeft } from "./usage";

/** 暫時轉送的期間上限 (分鐘)；永久轉送也帶這個值 */
export const FORWARD_MAX = 480;
/** 主機只用 1024 以上的 port (容器內的 port 不限) */
export const forwardable = (port: number) => Number.isInteger(port) && port >= 1024 && port <= 65535;
/** 網址：主機的 port */
export const forwardUrl = (hostPort: number) => `http://127.0.0.1:${hostPort}`;

/** 停止轉送的 body：主機的 port 與對象 (db 不帶 environment)；永久轉送帶 `permanent` (從設定移除) */
export const stopBody = (f: Pick<ForwardView, "port" | "environment" | "db" | "permanent">): ForwardStop => ({
  ...(f.db ? { port: f.port } : { port: f.port, environment: f.environment }),
  ...(f.permanent ? { permanent: true } : {}),
});

/** 容器 port 的轉送 (主機 port 可能不同)：Environment 的轉送中有沒有轉送這個容器 port */
export const forwardedFrom = (forwards: Pick<ForwardView, "container_port" | "port">[], containerPort: number) =>
  forwards.some((f) => (f.container_port ?? f.port) === containerPort);

/** 預設的主機 port：容器的 port 可用時同它，否則空白 (要使用者輸入) */
export const defaultHostPort = (containerPort: number, used: number[]): string =>
  forwardable(containerPort) && !used.includes(containerPort) ? String(containerPort) : "";

/** 期間的文字：永久，或剩餘時間 */
export function forwardPeriod(f: Pick<ForwardView, "permanent" | "until_ms">, now: number = Date.now()): string {
  if (f.permanent || f.until_ms === null) return "永久";
  return `剩餘 ${formatDuration(secondsLeft(f.until_ms, now))}`;
}

/** 還沒開始的轉送：容器沒在執行時等容器，執行中時多半是主機的 port 被占用 */
export function forwardWait(running: boolean): { label: string; why: string } {
  return running
    ? { label: "port 被占用", why: "容器在執行，但主機的 127.0.0.1 這個 port 可能被其他程式占用 (或容器剛啟動)；每 30 秒重試" }
    : { label: "等待容器", why: "容器沒在執行：容器啟動後開始轉送；每 30 秒重試" };
}
