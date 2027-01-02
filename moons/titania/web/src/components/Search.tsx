// 頂列的搜尋 (docs/web/screens.md#搜尋)：⌘K 或 Ctrl+K 開啟，找對話、任務、Agent、Artifacts、流程、環境、頁面與設定。
// 焦點留在輸入框，上下鍵移動、Enter 開啟、Esc 關閉；每一筆是連結，可以在新分頁開啟。

import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";
import type { AgentView, ChatList, EnvironmentView, FlowBrief, FlowList, TaskView } from "../api/types";
import { listedChats } from "../lib/chat";
import { useFeatures } from "../lib/features";
import { query } from "../lib/format";
import { HostTag, ItemScope, joinByTime, joinChats, tagged, useJoined, useMerged, type HostName, type OnHost } from "../lib/hosts";
import { useArtifacts, useOpenArtifact } from "../lib/openArtifact";
import { serverKeyword, useDebounced } from "../lib/paging";
import { MAC } from "../lib/platform";
import { href } from "../lib/router";
import { agentHits, artifactHits, chatHits, envHits, find, flowHits, serverWord, settingHits, suggested, taskHits, uniqueHits, type Found, type Hit, type SearchKind } from "../lib/search";
import { useTaskPhase } from "../lib/taskPhase";
import { AgentAvatar } from "./AgentAvatar";
import { Icon, type IconName } from "./Icon";
import { POLL } from "./OverviewContext";
import { Dialog, LoadBar, Txt } from "./ui";

/** 開關 (預設開啟) */
export const SEARCH_KEY = "web.search";

const ICON: Record<SearchKind, IconName> = { chat: "chat", task: "list", agent: "bot", artifact: "doc", flow: "flow", env: "box", page: "doc", setting: "gear" };

const joinFlows = (parts: readonly { host: HostName; data: FlowList }[]): FlowList => ({ flows: parts.flatMap((p): OnHost<FlowBrief>[] => tagged(p.host, p.data.flows)), runs: [] });
const byCreated = joinByTime<TaskView>((t) => Date.parse(t.created));
const moreKey = (g: Found) => `more ${g.kind}`;
const NONE: readonly never[] = [];

/** pages：可以開的頁面；flows：列出流程；host：設定屬於哪一台 */
interface Props {
  pages: readonly Hit[];
  flows: boolean;
  host: HostName;
}

export function Search(props: Props) {
  const [open, setOpen] = useState(false);
  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent) => {
      // Mac 的 Ctrl+K 是刪到行尾，留給輸入框
      if (e.defaultPrevented || e.key.toLowerCase() !== "k" || e.shiftKey || e.altKey || !(MAC ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey)) return;
      // 其他對話框開著時不疊上去
      if (document.querySelector("dialog[open]:not(.pop)")) return;
      e.preventDefault();
      setOpen((o) => !o);
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, []);
  return (
    <>
      <button type="button" className="hdr-find" aria-label="搜尋" aria-haspopup="dialog" aria-keyshortcuts={MAC ? "Meta+K" : "Control+K"} title={`搜尋 (${MAC ? "⌘K" : "Ctrl+K"})`} onClick={() => setOpen(true)}>
        <Icon name="search" size={16} />
        <span className="hdr-find-t">搜尋</span>
        <kbd>{MAC ? "⌘K" : "Ctrl K"}</kbd>
      </button>
      <Dialog open={open} title="搜尋" pop focus="input" onClose={() => setOpen(false)}>
        <Finder {...props} onClose={() => setOpen(false)} />
      </Dialog>
    </>
  );
}

/** 開著時才讀清單 */
function Finder({ pages, flows, host, onClose }: Props & { onClose: () => void }) {
  const id = useId();
  const [q, setQ] = useState("");
  const [all, setAll] = useState<ReadonlySet<SearchKind>>(new Set());
  /** 選到的那一筆的 key；清單更新、插入新的一組時仍是它。沒選過、不在了時為第一筆 */
  const [at, setAt] = useState<string | null>(null);
  const list = useRef<HTMLDivElement>(null);
  const { on } = useFeatures();
  const phase = useTaskPhase();
  const word = useDebounced(serverKeyword(serverWord(q)), 250);
  const chats = useJoined<ChatList>("/api/chats?status=all", joinChats, { ...POLL, keep: true });
  const agents = useMerged<AgentView>("/api/agents", { ...POLL, keep: true });
  // 伺服器只以標題篩選：最新的一批用來比對狀態、Agent 與編號，篩選過的用來找標題符合的舊任務
  const typed = q.trim() !== "";
  const recent = useMerged<TaskView>(typed ? `/api/tasks${query({ status: "all", q: "", agent: "" })}` : null, { ...POLL, keep: true }, byCreated);
  const named = useMerged<TaskView>(typed && word !== "" ? `/api/tasks${query({ status: "all", q: word, agent: "" })}` : null, { ...POLL, keep: true }, byCreated);
  const artifacts = useArtifacts();
  const openArtifact = useOpenArtifact();
  const flowList = useJoined<FlowList>(flows ? "/api/flows" : null, joinFlows, { ...POLL, keep: true });
  const envs = useMerged<EnvironmentView>("/api/environments", { ...POLL, keep: true });
  const sources = [chats, agents, recent, named, artifacts, flowList, envs];

  const chat = useMemo(() => chatHits(listedChats(chats.data)), [chats.data]);
  const hits = useMemo(
    () => [...chat, ...uniqueHits(taskHits([...(recent.data ?? NONE), ...(named.data ?? NONE)], phase)), ...agentHits(agents.data ?? NONE), ...artifactHits(artifacts.data?.artifacts ?? NONE), ...flowHits(flowList.data?.flows ?? NONE), ...envHits(envs.data ?? NONE), ...pages, ...settingHits(on, host)],
    [chat, recent.data, named.data, phase, agents.data, artifacts.data, flowList.data, envs.data, pages, on, host],
  );
  const empty = !typed;
  const groups = useMemo(() => (empty ? suggested(chat, pages) : find(hits, q, all)), [empty, chat, pages, hits, q, all]);

  /** 畫面上的選項依序 (「再顯示」也算) */
  const keys = groups.flatMap((g) => [...g.hits.map((h) => h.key), ...(g.rest > 0 ? [moreKey(g)] : [])]);
  const count = keys.length;
  const active = Math.max(0, at === null ? 0 : keys.indexOf(at));
  const options = () => [...(list.current?.querySelectorAll<HTMLElement>("[role=option]") ?? [])];
  useEffect(() => {
    // 新版瀏覽器會回傳 Promise，不能當成 effect 的清除函式。最上面那筆連同種類的名稱一起露出
    if (active === 0) list.current?.scrollTo({ top: 0 });
    else void options()[active]?.scrollIntoView({ block: "nearest" });
  }, [active]);

  const onKey = (e: KeyboardEvent) => {
    // Safari 確認選字的 Enter 在組字結束後才送出 (229)
    if (e.nativeEvent.isComposing || e.keyCode === 229 || count === 0) return;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      setAt(keys[(active + (e.key === "ArrowDown" ? 1 : count - 1)) % count]!);
    } else if (e.key === "Enter") {
      e.preventDefault();
      options()[active]?.click();
    }
  };
  const type = (v: string) => {
    setQ(v);
    setAt(null);
    setAll(new Set());
  };
  // 在新分頁開啟時留著
  const leave = (e: MouseEvent<HTMLAnchorElement>, h: Hit) => {
    if (e.metaKey || e.ctrlKey || e.shiftKey) return;
    onClose();
    if (h.artifact !== undefined && openArtifact !== null) {
      // 沒有自己的網址：在 Modal 打開，留在這一頁
      e.preventDefault();
      openArtifact({ host: h.host ?? null, chat: null, id: h.artifact, version: null });
      return;
    }
    // 網址相同時瀏覽器不通知：再捲到同一項設定
    if (e.currentTarget.hash === window.location.hash) window.dispatchEvent(new HashChangeEvent("hashchange", { oldURL: window.location.href }));
  };
  /** 展開一種：停在新列出的第一筆 */
  const expand = (g: Found) => {
    const next = new Set([...all, g.kind]);
    setAll(next);
    setAt(find(hits, q, next).find((x) => x.kind === g.kind)?.hits[g.hits.length]?.key ?? null);
  };

  // 按下時不讓輸入框失去焦點
  const option = (key: string) => {
    const i = keys.indexOf(key);
    return { id: `${id}-${i}`, role: "option", "aria-selected": i === active, tabIndex: -1, onMouseDown: (e: MouseEvent) => e.preventDefault(), onMouseMove: () => i !== active && setAt(key) };
  };
  // 這台讀取失敗，或有主機還沒讀到 (連不上)
  const partial = sources.some((s) => s.error !== null || s.unread.size > 0);
  const loading = !empty && (word !== serverKeyword(serverWord(q)) || sources.some((s) => s.loading));
  const old = [chats.data?.truncated && "對話", artifacts.data?.truncated && "Artifacts"].filter(Boolean).join("、");
  return (
    <>
      <div className="find-q">
        <Icon name="search" size={18} />
        <input type="text" role="combobox" aria-label="搜尋" aria-expanded={count > 0} aria-controls={`${id}-list`} aria-autocomplete="list" aria-activedescendant={count > 0 ? `${id}-${active}` : undefined} placeholder="搜尋對話、任務、設定…" value={q} maxLength={100} spellCheck={false} autoComplete="off" autoCapitalize="none" onChange={(e) => type(e.target.value)} onKeyDown={onKey} />
        <button type="button" className="icon-btn" aria-label="關閉" title="關閉 (Esc)" onClick={onClose}>
          <Icon name="x" />
        </button>
      </div>
      <LoadBar on={loading} />
      <div ref={list} id={`${id}-list`} className="find-list" role="listbox" aria-label="搜尋結果">
        {groups.map((g) => (
          <div key={g.kind} role="group" aria-labelledby={`${id}-${g.kind}`}>
            <div id={`${id}-${g.kind}`} className="find-h">
              {g.label}
            </div>
            {g.hits.map((h) => (
              <a key={h.key} {...option(h.key)} className="find-row" href={href(h.route)} onClick={(e) => leave(e, h)}>
                <ItemScope of={h}>
                  {h.agent === undefined ? <Icon name={h.icon ?? ICON[h.kind]} size={16} /> : <AgentAvatar name={h.agent} size="sm" />}
                  <Txt className="find-t" value={h.title} />
                  {h.sub !== "" && <span className="find-s">{h.sub}</span>}
                </ItemScope>
                <HostTag host={h.host} />
              </a>
            ))}
            {g.rest > 0 && (
              <div {...option(moreKey(g))} className="find-row find-more" onClick={() => expand(g)}>
                再顯示 {g.rest} 筆
              </div>
            )}
          </div>
        ))}
      </div>
      {!empty && count === 0 && !loading && !partial && <p className="find-none">找不到符合的項目</p>}
      {!empty && !loading && partial && <p className="find-none">有些清單讀不到，結果可能不完整</p>}
      {!empty && old !== "" && <p className="find-none">較舊的{old}不在搜尋範圍</p>}
      <span className="sr-only" role="status">
        {empty || loading ? "" : `${groups.reduce((n, g) => n + g.hits.length + g.rest, 0)} 筆結果`}
      </span>
    </>
  );
}
