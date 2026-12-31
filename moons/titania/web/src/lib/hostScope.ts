// 一段畫面屬於哪一台主機 (lib/hosts)。獨立一個檔案：useApi 與 hosts 都要用，不互相匯入。

import { createContext, useContext } from "react";

/** 加入的主機的名稱；null 為這台電腦 */
export type HostName = string | null;

export const HostContext = createContext<HostName>(null);
export const useHost = (): HostName => useContext(HostContext);

/** 主機的名稱：同 core 的規則 */
export const HOST_RE = /^[a-z][a-z0-9-]{0,31}$/;

/** 那一台的 API：`/api/x` → `/api/h/<主機>/x` */
export function hostPath(host: HostName | undefined, path: string): string {
  if (!host) return path;
  // 名稱不合格時不送出 (不會變成這台電腦的操作)
  if (!HOST_RE.test(host) || !path.startsWith("/api/")) throw new Error("invalid host path");
  return `/api/h/${host}/${path.slice("/api/".length)}`;
}

/** 一筆資料與它所在的主機；這台電腦的沒有 `host` */
export type OnHost<T> = T & { host?: string };

/** 這台電腦：從其他主機的畫面指回來時的寫法 */
export const HERE_REF = ".";

/** 這台電腦在畫面上的名稱 (有加入主機時) */
export const HERE = "manager";

/** `host` 欄位 (相對於 `scope`：沒有為同一台，`.` 為這台電腦) 指的是哪一台 */
export const hostOf = (scope: HostName, of: { host?: string } | null | undefined): HostName => (of?.host === undefined ? scope : of.host === HERE_REF ? null : of.host);

/** 換到 `to` 的畫面後，同一筆資料的 `host` */
export function rehost<T extends { host?: string }>(x: T, from: HostName, to: HostName): T {
  const abs = hostOf(from, x);
  const { host: _, ...rest } = x;
  return (abs === to ? rest : { ...rest, host: abs ?? HERE_REF }) as T;
}

/** 其他主機的 Agent、Thread 的寫法 (core 的 `far_name`)：`<主機>:<名稱或 id>` */
export const farName = (host: string, name: string): string => `${host}:${name}`;

/** [`farName`] 的主機與其餘；這台的主機為 null。以前的對話中寫成 `<主機>/…`，照樣認得 */
export function splitFar(name: string): [host: HostName, name: string] {
  const i = name.search(/[:/]/);
  return i < 0 ? [null, name] : [name.slice(0, i), name.slice(i + 1)];
}

/** 分辨各台的項目 (兩台的編號與 Agent 名稱會相同)；這台電腦的不變。只用在畫面與網址，顯示與送給 core 的用 [`farName`] */
export const hostKey = (host: string | null | undefined, key: string | number): string => (host ? `${host}/${key}` : String(key));
