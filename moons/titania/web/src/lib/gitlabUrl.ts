// 各主機設定的 gitlab.url：畫面上的 GitLab 參照 (`group/project!12`) 連到哪裡。
// 每台讀一次、各處共用；讀不到時自己再試，之前讀到的留著 (daemon 重啟的幾秒內，連結不會變回純文字)。

import { useSyncExternalStore } from "react";
import { api } from "../api/client";
import type { ConfigView } from "../api/types";
import { hostPath, useHost, type HostName } from "./hostScope";
import { onHostUp } from "./hostUp";
import { onSignedBackIn } from "./session";

/** 設定的 gitlab.url → 參照連結的開頭 (去掉結尾的 `/`)；不是 http(s)、帶帳密、query 或 fragment 時為 null */
export function gitlabUrlBase(url: unknown): string | null {
  if (typeof url !== "string") return null;
  const t = url.trim().replace(/\/+$/, "");
  let u: URL;
  try {
    u = new URL(t);
  } catch {
    return null;
  }
  if ((u.protocol !== "https:" && u.protocol !== "http:") || u.username !== "" || u.password !== "" || u.search !== "" || u.hash !== "" || /[\s?#@]/.test(t)) return null;
  return t;
}

/** 讀到後多久，再有新的畫面用到時重讀 (設定可能改了) */
const FRESH_MS = 60_000;
/** 換頁時重讀：剛改完設定回到對話，馬上用新的 */
const MOVED_MS = 3000;
const RETRY_MS = 3000;
const RETRY_MAX_MS = 60_000;

interface Entry {
  base: string | null;
  /** 讀到的時間；還沒讀到為 null */
  at: number | null;
  busy: boolean;
  /** 連續失敗幾次 */
  failed: number;
  timer: ReturnType<typeof setTimeout> | null;
  readonly listeners: Set<() => void>;
}

const entries = new Map<HostName, Entry>();

function entry(host: HostName): Entry {
  let e = entries.get(host);
  if (e === undefined) entries.set(host, (e = { base: null, at: null, busy: false, failed: 0, timer: null, listeners: new Set() }));
  return e;
}

function put(e: Entry, url: unknown): void {
  const base = gitlabUrlBase(url);
  e.at = Date.now();
  e.failed = 0;
  if (base === e.base) return;
  e.base = base;
  for (const l of [...e.listeners]) l();
}

function load(host: HostName): void {
  const e = entry(host);
  if (e.busy) return;
  if (e.timer !== null) clearTimeout(e.timer);
  e.timer = null;
  e.busy = true;
  // poll：不是使用者的操作，不延長登入的時間
  api<ConfigView>(hostPath(host, "/api/settings/config"), { poll: true })
    .then(
      (c) => put(e, c.entries.find((x) => x.key === "gitlab.url")?.value),
      () => {
        e.failed += 1;
        if (e.listeners.size > 0) e.timer = setTimeout(() => load(host), Math.min(RETRY_MS * 2 ** (e.failed - 1), RETRY_MAX_MS));
      },
    )
    .finally(() => {
      e.busy = false;
    });
}

function watch(host: HostName, l: () => void): () => void {
  const e = entry(host);
  e.listeners.add(l);
  if (e.timer === null && (e.at === null || Date.now() - e.at > FRESH_MS)) load(host);
  return () => {
    e.listeners.delete(l);
    if (e.listeners.size > 0 || e.timer === null) return;
    clearTimeout(e.timer);
    e.timer = null;
  };
}

onSignedBackIn(() => {
  for (const [host, e] of entries) if (e.listeners.size > 0) load(host);
});

onHostUp((host) => {
  const e = entries.get(host);
  if (e !== undefined && e.failed > 0 && e.listeners.size > 0) load(host);
});

if (typeof window !== "undefined") {
  window.addEventListener("hashchange", () => {
    for (const [host, e] of entries) if (e.at !== null && Date.now() - e.at > MOVED_MS) load(host);
  });
}

/** 直接指定，不讀取 (測試) */
export const setGitlabUrl = (host: HostName, url: unknown): void => put(entry(host), url);

/** 那一台 (預設為這一段畫面的主機) 的 GitLab 網址；沒有設定、還沒讀到時為 null */
export function useGitlabBase(of?: HostName): string | null {
  const scope = useHost();
  const host = of === undefined ? scope : of;
  const get = () => entry(host).base;
  // host 不變時 subscribe 要是同一個函式，否則每次畫都重新訂閱
  return useSyncExternalStore(subscriber(host), get, get);
}

const subscribers = new Map<HostName, (l: () => void) => () => void>();
function subscriber(host: HostName): (l: () => void) => () => void {
  let s = subscribers.get(host);
  if (s === undefined) subscribers.set(host, (s = (l) => watch(host, l)));
  return s;
}
