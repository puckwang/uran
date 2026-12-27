// 轉送 (環境容器內 listen 的 port → 主機的 127.0.0.1，或 https://<名稱>.localhost)

import type { ForwardStop, ForwardView } from "../api/types";
import { errorText } from "./coreText";
import { clean } from "./text";
import { formatDuration, secondsLeft } from "./usage";
import { checkHttpsName } from "./validate";

/** 暫時轉送的期間上限 (分鐘)；永久轉送也帶這個值 */
export const FORWARD_MAX = 480;
/** 主機只用 1024 以上的 port (容器內的 port 不限) */
export const forwardable = (port: number) => Number.isInteger(port) && port >= 1024 && port <= 65535;
/** 網址：主機的 port */
export const forwardUrl = (hostPort: number) => `http://127.0.0.1:${hostPort}`;
/** HTTPS 的網址；還不知道 port (`web.dev_port`) 時不寫 */
export const httpsUrl = (name: string, devPort: number | null) => `https://${name}.localhost${devPort === null ? "" : `:${devPort}`}`;
/** 這個轉送開啟的網址 */
export const urlOf = (f: Pick<ForwardView, "port" | "https">) => (f.https ? httpsUrl(f.https, f.port) : forwardUrl(f.port));
/** 這個轉送的簡稱 (按鈕與通知；HTTPS 轉送的 port 都相同，用名稱) */
export const forwardName = (f: Pick<ForwardView, "port" | "https">) => (f.https ? `${f.https}.localhost` : String(f.port));

/** 在這台電腦開的 port；`host` 是其他主機時由這台電腦另外開 (還沒開或開不了時為 null) */
export const forwardAt = (f: Pick<ForwardView, "port" | "local_port">, host: string | null): number | null => (host === null ? f.port : (f.local_port ?? null));

/** 停止轉送的 body：主機的 port 與對象 (db 不帶 environment)；HTTPS 轉送帶名稱；永久轉送帶 `permanent` (從設定移除) */
export const stopBody = (f: Pick<ForwardView, "port" | "environment" | "db" | "permanent" | "https">): ForwardStop => ({
  ...(f.db ? { port: f.port } : { port: f.port, environment: f.environment }),
  ...(f.https ? { https: f.https } : {}),
  ...(f.permanent ? { permanent: true } : {}),
});

/** 容器 port 的轉送 (主機 port 可能不同)：環境的轉送中有沒有轉送這個容器 port */
export const forwardedFrom = (forwards: Pick<ForwardView, "container_port" | "port">[], containerPort: number) =>
  forwards.some((f) => (f.container_port ?? f.port) === containerPort);

/** 預設的主機 port：容器的 port 可用時同它，否則空白 (要使用者輸入) */
export const defaultHostPort = (containerPort: number, used: number[]): string =>
  forwardable(containerPort) && !used.includes(containerPort) ? String(containerPort) : "";

/** 勾選 HTTPS 時先填的名稱：Environment 的名稱；不能當名稱或已有轉送使用時空白 (要使用者輸入) */
export const defaultHttpsName = (environment: string, used: Pick<ForwardView, "https">[]): string =>
  checkHttpsName(environment) === null && !used.some((f) => f.https === environment) ? environment : "";

/** 期間的文字：永久，或剩餘時間 */
export function forwardPeriod(f: Pick<ForwardView, "permanent" | "until_ms">, now: number = Date.now()): string {
  if (f.permanent || f.until_ms === null) return "永久";
  return `剩餘 ${formatDuration(secondsLeft(f.until_ms, now))}`;
}

/** 還沒開始的轉送：有失敗的原因時照實顯示；否則容器沒在執行時等容器，執行中時多半是主機的 port 被占用 */
export function forwardWait(running: boolean, error?: string | null): { label: string; why: string } {
  if (/^(?:starting|(?:building|starting) the HTTPS proxy\b.*)$/.test(error ?? "")) {
    return { label: "準備中", why: /^building/.test(error!) ? "正在建置 HTTPS proxy (第一次使用或更新後)，可能要幾分鐘" : "正在啟動 HTTPS proxy" };
  }
  if (error) return { label: /in use|used by another forward|^cannot listen on /.test(error) ? "port 被占用" : "開始失敗", why: `${clean(errorText(error) ?? error)}；每 30 秒重試` };
  return running
    ? { label: "port 被占用", why: "容器在執行，但主機的 127.0.0.1 這個 port 可能被其他程式占用 (或容器剛啟動)；每 30 秒重試" }
    : { label: "等待容器", why: "容器沒在執行：容器啟動後開始轉送；每 30 秒重試" };
}
