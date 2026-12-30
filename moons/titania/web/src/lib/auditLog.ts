// 稽核紀錄的「全部」：各台各自分頁，由新到舊接成一份 (docs/hosts.md)。稽核的 API 不能訂閱，按「重新整理」才更新

import { useEffect, useMemo, useRef, useState } from "react";
import { ApiError } from "../api/client";
import type { AuditSummary } from "../api/types";
import { apiOn, tagged, useHost, useHosts, useMerging, type HostName, type OnHost, type Part } from "./hosts";
import { MAX_PAGE, pageCount } from "./paging";
import { useApi } from "./useApi";

/** 一台已讀的部分 (新的在前)；`more`：還有更早的 */
export interface LogPart<T> {
  host: HostName;
  entries: readonly T[];
  more: boolean;
}

const time = (x: { ts: string }): number => Date.parse(x.ts);

/** 接上下一頁。讀的期間有新紀錄時，前一頁的最後幾筆會再出現在下一頁的開頭：不重複列 */
export function stitch<T>(read: readonly T[], next: readonly T[]): T[] {
  const [a, b] = [read.map((x) => JSON.stringify(x)), next.map((x) => JSON.stringify(x))];
  for (let n = Math.min(a.length, b.length); n > 0; n--) if (b.slice(0, n).every((x, i) => x === a[a.length - n + i])) return [...read, ...next.slice(n)];
  return [...read, ...next];
}

/** 合在一起，由新到舊。還有更早紀錄的主機只讀到某個時間：比它早的先不列，否則中間會少那一台的 */
export function mergeLog<T extends { ts: string }>(parts: readonly LogPart<T>[]): { entries: OnHost<T>[]; more: boolean } {
  const rest = parts.filter((p) => p.more && p.entries.length > 0);
  const from = Math.max(-Infinity, ...rest.map((p) => time(p.entries[p.entries.length - 1]!)));
  const all = parts.flatMap((p) => tagged(p.host, p.entries as readonly (T & object)[]) as OnHost<T>[]);
  return { entries: all.filter((x) => time(x) >= from).sort((a, b) => time(b) - time(a)), more: rest.length > 0 };
}

/** 各台的摘要加總 */
export function joinSummary(parts: readonly Part<AuditSummary>[]): AuditSummary {
  const sum = (k: Exclude<keyof AuditSummary, "missing">) => parts.reduce((n, p) => n + p.data[k], 0);
  return {
    tool_calls: sum("tool_calls"),
    tool_failures: sum("tool_failures"),
    rejected_tools: sum("rejected_tools"),
    egress: sum("egress"),
    egress_blocked: sum("egress_blocked"),
    package_requests: sum("package_requests"),
    package_denied: sum("package_denied"),
    unparsed: sum("unparsed"),
    missing: [...new Set(parts.flatMap((p) => p.data.missing))],
  };
}

export interface EachState<T> {
  /** 讀到的各台，這台在前 */
  parts: readonly Part<T>[];
  /** 各台最後讀到的時間 */
  seen: ReadonlyMap<string, number>;
  error: string | null;
  loading: boolean;
  reload: () => void;
}

const why = (e: unknown) => (e instanceof ApiError ? e.message : "請求失敗");

/** 在這台與連得上的主機各讀一次；不是「全部」或 `path` 為 null 時不讀。斷線的保留讀過的，連上後只重讀那一台 */
export function useEach<T>(path: string | null): EachState<T> {
  const scope = useHost();
  const merging = useMerging();
  const hosts = useHosts();
  const on = merging && path !== null ? ["", ...hosts.filter((h) => h.state === "connected").map((h) => h.name)].join("\n") : null;
  const [tick, setTick] = useState(0);
  const [got, setGot] = useState<{ path: string | null; by: ReadonlyMap<string, { data: T; at: number }> }>({ path: null, by: new Map() });
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(0);
  const run = useRef<{ key: string; ctl: AbortController; asked: Set<string> } | null>(null);
  const stop = () => {
    run.current?.ctl.abort();
    run.current = null;
  };
  useEffect(() => stop, []);
  useEffect(() => {
    if (on === null || path === null) return stop();
    const key = JSON.stringify([scope, path, tick]);
    if (run.current?.key !== key) {
      stop();
      run.current = { key, ctl: new AbortController(), asked: new Set() };
      setPending(0);
      setError(null);
    }
    const { ctl, asked } = run.current!;
    const names = on.split("\n");
    for (const n of asked) if (!names.includes(n)) asked.delete(n);
    for (const name of names.filter((n) => !asked.has(n))) {
      asked.add(name);
      setPending((n) => n + 1);
      apiOn(name === "" ? scope : name)<T>(path, { signal: ctl.signal })
        .then((data) => {
          if (!ctl.signal.aborted) setGot((g) => ({ path, by: new Map(g.path === path ? g.by : []).set(name, { data, at: Date.now() }) }));
        })
        .catch((e: unknown) => {
          // 其他主機讀不到時在內容旁說明
          if (!ctl.signal.aborted && name === "") setError(why(e));
        })
        .finally(() => {
          if (!ctl.signal.aborted) setPending((n) => n - 1);
        });
    }
  }, [on, path, tick, scope]);
  const names = hosts.map((h) => h.name).join("\n");
  const { parts, seen } = useMemo(() => {
    const by = got.path === path && on !== null ? got.by : new Map<string, { data: T; at: number }>();
    return {
      parts: ["", ...names.split("\n").filter(Boolean)].flatMap((n) => (by.has(n) ? [{ host: n === "" ? scope : n, data: by.get(n)!.data }] : [])),
      seen: new Map([...by].map(([n, v]) => [n, v.at])),
    };
  }, [got, path, on === null, names, scope]);
  return { parts, seen, error, loading: pending > 0, reload: () => setTick((t) => t + 1) };
}

/** 各台的一份資料：看全部時每台各讀一次，否則只讀這一台。`at` 取某一台的 */
export function useAt<T>(path: string | null): { at: (host: HostName) => T | null; all: readonly T[]; reload: () => void } {
  const merging = useMerging();
  const one = useApi<T>(merging ? null : path);
  const each = useEach<T>(path);
  if (merging) return { at: (host) => each.parts.find((p) => p.host === host)?.data ?? null, all: each.parts.map((p) => p.data), reload: each.reload };
  return { at: () => one.data, all: one.data === null ? [] : [one.data], reload: one.reload };
}

interface Page<T> {
  entries: T[];
  total: number;
}

/** 合在一起的紀錄；`url(page)` 為一頁的路徑 (null：不是「全部」)。`older` 讀更早的 */
export function useMergedLog<T extends { ts: string }>(url: ((page: number) => string) | null, size: number) {
  const scope = useHost();
  const first = useEach<Page<T>>(url === null ? null : url(1));
  // `first`：接在哪一次讀到的第一頁後面；重新讀過 (重新整理、換篩選、重新連上) 的那一台從頭開始
  const [rest, setRest] = useState<ReadonlyMap<HostName, { first: Page<T>; entries: T[]; pages: number }>>(new Map());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const parts = first.parts.map((p) => {
    const kept = rest.get(p.host);
    const read = kept?.first === p.data ? kept : { first: p.data, entries: p.data.entries, pages: 1 };
    return { host: p.host, ...read, more: read.pages < Math.min(MAX_PAGE, pageCount(p.data.total, size)) };
  });
  const older = async () => {
    if (url === null || busy) return;
    setBusy(true);
    setError(null);
    await Promise.all(
      parts
        .filter((p) => p.more)
        .map(async ({ host, first: from, entries, pages }) => {
          try {
            const d = await apiOn(host)<Page<T>>(url(pages + 1));
            setRest((r) => new Map(r).set(host, { first: from, entries: stitch(entries, d.entries), pages: pages + 1 }));
          } catch (e) {
            setError(host === scope ? why(e) : `讀不到 ${host} 更早的紀錄`);
          }
        }),
    );
    setBusy(false);
  };
  return { ...mergeLog(parts), seen: first.seen, loading: first.loading, busy, error: error ?? first.error, read: first.parts.length > 0, older: () => void older(), reload: first.reload };
}
