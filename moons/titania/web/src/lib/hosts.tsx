// 加入的主機 (docs/hosts.md)：畫面的一段屬於哪一台、那一段的 API 與連結、把各台的清單合在一起。
//
// `null` 是這台電腦。HostScope 包住的元件不用知道自己在哪一台：useApi、useHostApi、useHref、useGo 都會加上主機。
// 合併的清單以 useMerged 讀取，每一筆帶 `host`，畫面上各自包一層 HostScope。沒有加入主機時與原本完全相同。

import { createContext, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { api, type ApiOptions as CallOptions } from "../api/client";
import type { ChatList, ChatView, HostView, RestartView, ThreadList } from "../api/types";
import { Icon } from "../components/Icon";
import { Select } from "../components/Select";
import { errorText } from "./coreText";
import { query } from "./format";
import { downTip, useHostTick } from "./hostStatus";
import { cameUp, hostUp } from "./hostUp";
import { prefStore } from "./prefs";
import { go, hashOn, href, mergedPage, type Route } from "./router";
import { subscribe } from "./stream";
import { clean } from "./text";
import { useApi, type ApiOptions, type ApiState } from "./useApi";
import { sendText } from "./keyWarning";
import { HERE, HERE_REF, HOST_RE, HostContext, hostOf, hostPath, useHost, type HostName, type OnHost } from "./hostScope";

export { HERE, hostKey, hostOf, hostPath, rehost, useHost, type HostName, type OnHost } from "./hostScope";

/** 只看這台電腦：清單不合併其他主機 */
const Solo = createContext(false);

export function HostScope({ host, solo = false, children }: { host: HostName; solo?: boolean; children: ReactNode }) {
  return (
    <HostContext.Provider value={host}>
      <Solo.Provider value={solo}>{children}</Solo.Provider>
    </HostContext.Provider>
  );
}

/** 一筆項目自己的主機 (沒有標時與外層相同)。換一台時重新掛載：不會用到另一台同編號項目的內容 */
export function ItemScope({ of, children }: { of: { host?: string } | null | undefined; children: ReactNode }) {
  const host = hostOf(useHost(), of);
  return (
    <HostContext.Provider key={host ?? ""} value={host}>
      {children}
    </HostContext.Provider>
  );
}

/** 主機的圖示與說明：主控的一台與其他台不同 */
export const hostLook = (host: string | null | undefined): { icon: "hub" | "server"; note: string } => (!host || host === HERE_REF || host === HERE ? { icon: "hub", note: "主控的主機" } : { icon: "server", note: "加入的主機" });

// ---------------------------------------------------------------- 在那一台執行

export type HostApi = <T>(path: string, opts?: CallOptions) => Promise<T>;

/** 在 `host` 呼叫 API */
export const apiOn =
  (host: HostName): HostApi =>
  (path, opts) =>
    api(hostPath(host, path), opts);

/** 這一段畫面所屬主機的 API */
export function useHostApi(): HostApi {
  const host = useHost();
  return useMemo(() => apiOn(host), [host]);
}

/** 連結沒有指定主機時，留在這一段畫面的主機 */
const at = (host: HostName, route: Route): Route => (route.host === undefined ? { ...route, host } : route);

export type Href = (route: Route) => string;

export function useHref(): Href {
  const host = useHost();
  return useMemo(() => (route: Route) => href(at(host, route)), [host]);
}

export function useGo(): (route: Route, replace?: boolean) => void {
  const host = useHost();
  return useMemo(() => (route: Route, replace?: boolean) => go(at(host, route), replace), [host]);
}

/** 寫成網址的連結 (`#/…`) 留在這一段畫面的主機 */
export function useHash(): (hash: string) => string {
  const host = useHost();
  return useMemo(() => (hash: string) => hashOn(host, hash), [host]);
}

/** 送出使用者寫的文字 (含 key 形狀時先詢問)，在這一段畫面的主機 */
export function useSendText(): <T>(path: string, body: Record<string, unknown>) => Promise<T> {
  const host = useHost();
  return useMemo(() => (path, body) => sendText(hostPath(host, path), body), [host]);
}

// ---------------------------------------------------------------- 主機清單

const HostsContext = createContext<readonly HostView[]>([]);
/** 這台電腦的設定跟著哪一台 (沒有取名為空字串)；沒有跟著為 null */
const LeaderContext = createContext<string | null>(null);
export const useLeader = (): string | null => useContext(LeaderContext);

const RETRY_MS = 3000;

/** 讀一次主機清單，各處共用 */
export function HostsProvider({ children }: { children: ReactNode }) {
  const { data, error, loading, reload } = useApi<HostView[]>("/api/hosts", { poll: true, keep: true });
  // 第一次就讀不到時再試：沒有清單時，其他主機的畫面與連結都不能用
  const lost = data === null && error !== null && !loading;
  useEffect(() => {
    if (!lost) return;
    const id = window.setTimeout(reload, RETRY_MS);
    return () => window.clearTimeout(id);
  }, [lost, reload]);
  const last = useRef<readonly HostView[]>([]);
  // 內容相同時是同一個物件：各台的訂閱不重來
  if (data && JSON.stringify(data) !== JSON.stringify(last.current)) last.current = data;
  const list = last.current;
  const was = useRef<ReadonlyMap<string, string>>(new Map());
  useEffect(() => {
    const up = cameUp(was.current, list);
    was.current = new Map(list.map((h) => [h.name, h.state]));
    up.forEach(hostUp);
  }, [list]);
  const leader = useApi<RestartView>("/api/system/restart/status", { poll: true, keep: true }).data?.follows ?? null;
  return (
    <LeaderContext.Provider value={leader}>
      <HostsContext.Provider value={last.current}>{children}</HostsContext.Provider>
    </LeaderContext.Provider>
  );
}

export const useHosts = (): readonly HostView[] => useContext(HostsContext);

/** 全部頁共用的選擇：空字串為全部，`.` 為只看這台電腦，其他為主機的名稱 */
export const ONLY_HERE = HERE_REF;
const picked = prefStore<string>("uran.host", (raw) => (raw !== null && (raw === ONLY_HERE || HOST_RE.test(raw)) ? raw : ""));

/** 選的主機已經移除時當成全部 */
export function usePick(): [string, (v: string) => void] {
  const hosts = useHosts();
  const [v, set] = picked.use();
  return [hosts.length > 0 && (v === ONLY_HERE || hosts.some((h) => h.name === v)) ? v : "", set];
}

/** 這一頁屬於哪裡：合在一起的清單依選的主機，其他的依網址 */
export function pageScope(route: Route, pick: string): { host: HostName; solo: boolean } {
  if (mergedPage(route)) return pick === ONLY_HERE ? { host: null, solo: true } : { host: pick === "" ? null : pick, solo: false };
  // 稽核連到某個項目的紀錄：只看它那一台
  return { host: route.host ?? null, solo: route.page === "audit" && !route.host };
}

// ---------------------------------------------------------------- 新增時選主機

const Choice = createContext<{ host: HostName; set: (h: HostName) => void } | null>(null);

/** 在合在一起的頁新增：其中的 HostField 選在哪一台，選了就在那一台執行 */
export function HostChoice({ children }: { children: ReactNode }) {
  const scope = useHost();
  const [host, set] = useState<HostName>(null);
  const hosts = useHosts();
  // 移除的主機不留
  const now = hosts.some((h) => h.name === host) ? host : null;
  if (scope !== null || hosts.length === 0) return children;
  return (
    <Choice.Provider value={{ host: now, set }}>
      <HostScope host={now}>{children}</HostScope>
    </Choice.Provider>
  );
}

/** 選主機的欄位；不需要選時不顯示。連不上的不能選 */
export function HostField() {
  const choice = useContext(Choice);
  const hosts = useHosts();
  const now = useHostTick(hosts);
  if (choice === null) return null;
  return (
    <div className="field">
      <div className="field-c">
        <span className="field-l" aria-hidden="true">
          主機
        </span>
        <Select name="host" label="主機" value={choice.host ?? ""} options={[{ value: "", label: HERE, ...hostLook(null) }, ...hosts.map((h) => ({ ...hostLook(h.name), value: h.name, label: h.name, bad: downTip(h, now), disabled: h.state !== "connected" }))]} onChange={(v) => choice.set(v === "" ? null : v)} />
      </div>
    </div>
  );
}

// ---------------------------------------------------------------- 合併

/** 加上主機；這台電腦的原樣 */
export const tagged = <T extends object>(host: HostName, items: readonly T[]): OnHost<T>[] => (host === null ? (items as OnHost<T>[]) : items.map((x) => ({ ...x, host })));

export interface HostData<T> {
  host: HostName;
  data: T | null;
  /** 收到資料的時間 (Date.now) */
  at: number;
  error: string | null;
}

/** 各台最後收到的資料：換頁後那一台連不上時還看得到。登出時清除 */
const kept = new Map<string, { data: unknown; at: number }>();
const KEPT_MAX = 128;
export const clearHostData = (): void => kept.clear();

function keep(path: string, data: unknown): void {
  kept.delete(path);
  kept.set(path, { data, at: Date.now() });
  if (kept.size > KEPT_MAX) kept.delete(kept.keys().next().value!);
}

/** 最後收到那一台資料的時間；沒有收過為 null */
export function lastSeenAt(host: string): number | null {
  let last: number | null = null;
  for (const [path, v] of kept) if (path.startsWith(hostPath(host, "/api/")) && v.at > (last ?? 0)) last = v.at;
  return last;
}

const EMPTY: readonly never[] = [];
const nameOf = (n: string): HostName => (n === HERE_REF ? null : n);

/** 加入的主機各自的資料。已在某一台的畫面中 (HostScope) 時沒有其他主機。`path` 為 null 時不讀 */
export function useRemotes<T>(path: string | null): readonly HostData<T>[] {
  const scope = useHost();
  const solo = useContext(Solo);
  const hosts = useHosts();
  return useOthers<T>(scope === null && !solo ? hosts.map((h) => h.name) : EMPTY, path);
}

/** `on` 的各台 (`.` 為這台電腦) 的資料，只用即時更新：一台沒有回應時，不占用瀏覽器的連線 (寫入後伺服器會立即推送) */
function useOthers<T>(on: readonly string[], path: string | null): readonly HostData<T>[] {
  const names = path !== null ? on.join("\n") : "";
  const [state, setState] = useState<ReadonlyMap<string, HostData<T>>>(new Map());
  useEffect(() => {
    if (names === "" || path === null) return;
    const list = names.split("\n");
    setState(
      new Map(
        list.map((host) => {
          const old = kept.get(hostPath(nameOf(host), path));
          return [host, { host: nameOf(host), data: (old?.data as T | undefined) ?? null, at: old?.at ?? 0, error: null }];
        }),
      ),
    );
    const stops = list.map((host) =>
      subscribe(hostPath(nameOf(host), path), (e) => {
        const ok = e.status >= 200 && e.status < 300;
        if (ok) keep(hostPath(nameOf(host), path), e.body);
        const why = (e.body as { error?: unknown } | null)?.error;
        setState((s) => {
          const old = s.get(host);
          const next: HostData<T> = ok
            ? { host: nameOf(host), data: e.body as T, at: Date.now(), error: null }
            : // 連不上時保留最後的資料
              { host: nameOf(host), data: old?.data ?? null, at: old?.at ?? 0, error: typeof why === "string" ? why : "請求失敗" };
          return new Map(s).set(host, next);
        });
      }),
    );
    return () => stops.forEach((stop) => stop());
  }, [names, path]);
  return useMemo(() => (names === "" ? (EMPTY as readonly HostData<T>[]) : names.split("\n").flatMap((n) => state.get(n) ?? [])), [names, state]);
}

/** 一台的資料還不能看或不是最新的原因 */
export interface Unread {
  host: string;
  /** down：沒有連上；failed：連著但讀取失敗；loading：還在讀 */
  why: "down" | "failed" | "loading";
  /** 有上次讀到的 */
  stale: boolean;
  /** 原因的說明 (滑過 `!`) */
  tip?: string;
}

/** 連不上、讀取失敗與還在讀分開說明；讀得到時為 null */
export function unreadOf(o: Pick<HostData<unknown>, "data" | "error"> | undefined, h: HostView, now: number): Unread | null {
  const stale = (o?.data ?? null) !== null;
  const tip = downTip(h, now);
  if (tip !== undefined) return { host: h.name, why: "down", stale, tip };
  const error = o?.error ?? null;
  if (error !== null) return { host: h.name, why: "failed", stale, tip: clean(errorText(error) ?? error) };
  return stale ? null : { host: h.name, why: "loading", stale };
}

/** 主對話在各台的 Thread：同一台的原樣，其他台的帶 `host` ([`hostOf`])。`unread`：讀不到或不是最新的主機 */
export function useThreads(chat: Pick<ChatView, "id" | "threads" | "thread_hosts"> | null): { threads: readonly OnHost<ChatView>[]; unread: readonly Unread[]; reload: () => void } {
  const hosts = useHosts();
  const reach = useReach();
  const path = chat === null ? null : `/api/chats/threads${query({ id: chat.id })}`;
  const own = useApi<ThreadList>(chat !== null && (chat.threads ?? 0) > 0 ? path : null, { poll: true, keep: true, keepKey: chat?.id ?? "" });
  const on = (chat?.thread_hosts ?? []).filter(reach);
  const others = useOthers<ThreadList>(on, path);
  const threads = useMemo(() => [...(own.data?.threads ?? []), ...others.flatMap((o) => (o.data?.threads ?? []).map((t): OnHost<ChatView> => ({ ...t, host: o.host ?? HERE_REF })))], [own.data, others]);
  const now = useHostTick(hosts);
  const unread = useMemo(
    () =>
      on.flatMap((name) => {
        const h = hosts.find((x) => x.name === name);
        const u = h === undefined ? null : unreadOf(others.find((o) => o.host === name), h, now);
        return u === null ? [] : [u];
      }),
    [others, hosts, on.join(), now],
  );
  return { threads, unread, reload: own.reload };
}

/** 這個畫面看得到的主機 (`host` 同 hostOf)：加入的主機，以及從其他主機指回來的這台電腦 */
export function useReach(): (host: string | undefined) => boolean {
  const scope = useHost();
  const hosts = useHosts();
  return (host) => host === undefined || (hosts.some((h) => h.name === host) || (scope !== null && host === HERE_REF));
}

/** 還沒讀到資料的主機 */
export interface MergedState<T> extends ApiState<T> {
  unread: ReadonlySet<string>;
}

/** 一台的那一份；`host` 為 null 是這台電腦 */
export interface Part<T> {
  host: HostName;
  data: T;
}

/**
 * 這台電腦與各主機的同一份資料，以 `join` 合在一起；畫面屬於某一台時只有那一台的。
 * 載入中、錯誤與重新整理以這台電腦的為準：連不上的主機另有提示
 */
export function useJoined<T>(path: string | null, join: (parts: readonly Part<T>[]) => T, opts: ApiOptions = {}): MergedState<T> {
  const scope = useHost();
  const here = useApi<T>(path, opts);
  const remotes = useRemotes<T>(path);
  const data = useMemo(() => {
    if (here.data === null) return null;
    const parts = [{ host: scope, data: here.data }, ...remotes.flatMap((r) => (r.data === null ? [] : [{ host: r.host, data: r.data }]))];
    // 沒有加入主機時與原本相同
    return parts.length === 1 && scope === null ? here.data : join(parts);
  }, [here.data, remotes, scope]);
  const unread = useMemo(() => new Set(remotes.flatMap((r) => (r.data === null && r.host !== null ? [r.host] : []))), [remotes]);
  return { ...here, data, unread };
}

type JoinList<T> = (parts: readonly Part<OnHost<T>[]>[]) => OnHost<T>[];

const joinLists = <T extends object>(parts: readonly Part<OnHost<T>[]>[]): OnHost<T>[] => parts.flatMap((p) => tagged(p.host, p.data));

/** 多台時新的在前 (一台的照原本的順序) */
export const joinByTime =
  <T extends object>(time: (x: T) => number): JoinList<T> =>
  (parts) => {
    const all = joinLists(parts);
    return parts.length === 1 ? all : all.sort((a, b) => time(b) - time(a));
  };

/** 主對話的 Thread 數加上清單中在其他台的 (各台只數自己的) */
function countFar(chats: OnHost<ChatView>[]): OnHost<ChatView>[] {
  const at = new Map(chats.map((c) => [c.id, c.host]));
  const far = new Map<string, number>();
  for (const c of chats) if (c.parent && at.has(c.parent) && at.get(c.parent) !== c.host) far.set(c.parent, (far.get(c.parent) ?? 0) + 1);
  return far.size === 0 ? chats : chats.map((c) => (far.has(c.id) ? { ...c, threads: (c.threads ?? 0) + far.get(c.id)! } : c));
}

/** 對話清單的合併：最近有活動的在前 (同 core 的順序) */
export const joinChats = (parts: readonly Part<ChatList>[]): ChatList => ({
  chats: countFar(joinByTime<ChatView>((c) => c.updated_ms)(parts.map((p) => ({ host: p.host, data: p.data.chats })))),
  runs: joinByTime<NonNullable<ChatList["runs"]>[number]>((r) => r.updated_ms)(parts.map((p) => ({ host: p.host, data: p.data.runs ?? [] }))),
  truncated: parts.some((p) => p.data.truncated),
});

/** 清單的合併：其他主機的每一筆帶 `host` */
export const useMerged = <T extends object>(path: string | null, opts: ApiOptions = {}, join: JoinList<T> = joinLists): MergedState<OnHost<T>[]> => useJoined<OnHost<T>[]>(path, join, opts);

/** 這一段的清單把其他主機的合在一起 */
export const useMerging = (): boolean => {
  const [host, solo, hosts] = [useHost(), useContext(Solo), useHosts()];
  return host === null && !solo && hosts.length > 0;
};

/** 整頁都屬於這一台：清單中不再逐筆標 */
const PageHost = createContext<HostName>(null);

/**
 * 這一段畫面那台的設定可以改哪些 (core 也會擋)：跟著別台的只有依機器而定的 (`own`)，在被跟著的那台改其他的；
 * 沒有跟著這台電腦的主機一律只能看
 */
export function useConfigurable(): "all" | "own" | "none" {
  const [host, hosts, leader] = [useHost(), useHosts(), useLeader()];
  if (host === null) return leader === null ? "all" : "own";
  return hosts.some((h) => h.name === host && h.follow) ? "own" : "none";
}
export const useCanConfigure = (): boolean => useConfigurable() === "all";

/** 畫面所屬那台的名稱。主控的是 `manager`；跟著別台的，在它自己的 WebUI 沒有名稱 (`manager` 是被跟著的那台) */
export function useHereName(): string {
  const [host, leader] = [useHost(), useLeader()];
  return host ?? (leader === null ? HERE : "這台電腦");
}

/** 不能在這裡改的設定要到哪裡改 (按鈕停用時的說明) */
export function useWhere(): string {
  const [host, hosts, leader] = [useHost(), useHosts(), useLeader()];
  if (host === null) return leader ? `請到 ${leader} 改` : "請到被跟著的電腦改";
  return hosts.some((h) => h.name === host && h.follow) ? `請改 ${HERE} 的` : `請到 ${host} 改`;
}

/** 依機器而定的設定：設定跟著別台時仍可以改 */
export const OwnScope = ({ children }: { children: ReactNode }) => <ReadOnlyScope on={useConfigurable() === "none"}>{children}</ReadOnlyScope>;

/** Secret 與金鑰：設定跟著這台的主機可以寫入 (讀不回來)，其他主機的只能看 */
export const KeysScope = OwnScope;

/** 標題旁的說明：這些只能在那一台改 */
export function KeysThere() {
  const [host, can] = [useHost(), useConfigurable()];
  return host === null || can !== "none" ? null : <span className="tag">只能在 {host} 改</span>;
}

/** 只能看：儲存、新增、開關停用 */
const ReadOnly = createContext(false);
export const useReadOnly = (): boolean => useContext(ReadOnly);
export const ReadOnlyScope = ({ on, children }: { on: boolean; children: ReactNode }) => <ReadOnly.Provider value={on}>{children}</ReadOnly.Provider>;

/** 頁面所屬的主機 */
export function PageScope({ host, solo, children }: { host: HostName; solo: boolean; children: ReactNode }) {
  return (
    <PageHost.Provider value={host}>
      <HostScope host={host} solo={solo}>
        {children}
      </HostScope>
    </PageHost.Provider>
  );
}

/** 清單中的主機名稱；這台電腦的 (`here`：也標) 與整頁都屬於它的 (`always`：也標) 不標 */
export function HostTag({ host, here = false, always = false }: { host: string | null | undefined; here?: boolean; always?: boolean }) {
  const down = useHosts().some((h) => h.name === host && h.state !== "connected");
  const page = useContext(PageHost);
  if (!host || host === HERE_REF) return here || host ? <HostLabel host={null} /> : null;
  if (host === page && !always) return null;
  return <HostLabel host={host} down={down} />;
}

function HostLabel({ host, down = false }: { host: string | null; down?: boolean }) {
  const { icon, note } = hostLook(host);
  const name = host ?? HERE;
  return (
    <span className={down ? "host-tag off" : "host-tag"} title={`${note} ${name}${down ? " (連不上)" : ""}`}>
      <Icon name={icon} size={12} />
      <span className="sr-only">{note}</span>
      <span className="host-tag-n">{name}</span>
    </span>
  );
}
