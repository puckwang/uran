// Agent 頁的「記憶」(docs/web/screens.md)：Claude Code 自己記的檔案。查詢、標出太大的、修改、刪除。

import { useEffect, useRef, useState } from "react";

import type { ChatStarted, MemoryNote, MemoryNotes, MemoryText } from "../api/types";
import { useMounted, useOpenStarted } from "../components/ChatDialogs";
import { FileEditor } from "../components/FileEditor";
import { Icon } from "../components/Icon";
import { Waiting } from "../components/Orbit";
import { Btn, Confirm, InfoTip, InlineError, LoadFailed, MessageBar, SearchBox, Txt, When } from "../components/ui";
import { MEMORY_INDEX, MEMORY_SAVE_MAX, memorySize, sizeText, sortNotes, tidyMemoryPrompt, tooLarge } from "../lib/agentMemory";
import { query } from "../lib/format";
import { useHost, useHostApi, useHosts } from "../lib/hosts";
import { clean } from "../lib/text";
import { useUnsaved } from "../lib/unsaved";
import { useAction, useApi } from "../lib/useApi";
import { nfc } from "../lib/validate";

const HELP = "Agent 自己記下的事。\nMEMORY.md 是目錄，每個新 session 都會讀。其他檔案需要時才讀。\n超過 200 行或 25 KiB 標為「太大」：MEMORY.md 後面的部分不會載入，其他檔案每讀一次就多佔 context。\n請 Agent 整理：先備份全部的記憶，再開一段新對話，請 Agent 直接縮短太大的檔案。";
const SEARCH_MS = 250;

/** 打開編輯的檔案：`from`、`base` 是起點的內容與 SHA-256 */
interface Draft {
  text: string;
  from: string;
  base: string;
}
type Drafts = Readonly<Record<string, Draft>>;
const dirty = (d: Draft | undefined): boolean => d !== undefined && d.text !== d.from;

/** 一個檔案的內容與編輯；打開時才讀 */
function NoteEditor({ agent, file, draft, onDraft, onSaved }: { agent: string; file: string; draft: Draft | undefined; onDraft: (d: (now: Draft | undefined) => Draft | undefined) => void; onSaved: () => void }) {
  const api = useHostApi();
  const act = useAction();
  const got = useApi<MemoryText>(`/api/agents/memory${query({ name: agent, file })}`);
  const now = draft ?? (got.data && { text: got.data.text, from: got.data.text, base: got.data.sha256 });
  if (!now) return got.error !== null ? <LoadFailed error={got.error} onRetry={got.reload} /> : <Waiting text="讀取記憶中" />;
  const size = memorySize(now.text);
  const over = size.bytes > MEMORY_SAVE_MAX;
  const save = () => {
    const sent = nfc(now.text);
    void act
      .run(async () => {
        const r = await api<MemoryText>("/api/agents/memory/save", { method: "POST", body: { name: agent, file, text: sent, base: now.base } });
        // 存檔時又打了字：草稿照留，以存好的內容為新的起點
        onDraft((d) => ({ text: d === undefined || d.text === now.text ? r.text : d.text, from: r.text, base: r.sha256 }));
      }, `已儲存 ${clean(file)}`)
      .then((ok) => ok && onSaved());
  };
  return (
    <div className="am-edit">
      <FileEditor kind="markdown" name="agent_memory" label={clean(file)} rows={14} value={now.text} onChange={(text) => onDraft((d) => ({ ...(d ?? now), text }))} />
      <div className="ag-actions">
        <span className={tooLarge(size) ? "am-size warn" : "am-size"}>{sizeText(file, size)}</span>
        {over && <span className="field-e">超過 64 KiB，刪減後才能儲存</span>}
        <span className="sp" />
        {dirty(draft) && (
          <Btn
            disabled={act.busy}
            onClick={() => {
              act.setError(null);
              onDraft(() => undefined);
              got.reload();
            }}
          >
            放棄修改
          </Btn>
        )}
        <Btn primary busy={act.busy} disabled={!dirty(draft) || over} onClick={save}>
          儲存
        </Btn>
      </div>
      {act.error && <InlineError error={act.error} />}
      <MessageBar error={null} notice={act.notice} />
    </div>
  );
}

/** `active`：正在看這個區塊 (第一次看才讀)；`refresh` 改變時重新讀取 */
export function AgentMemory({ agent, active, refresh }: { agent: string; active: boolean; refresh: number }) {
  const api = useHostApi();
  const host = useHost();
  const synced = useHosts().some((h) => h.memory && h.memory.mode !== "off");
  const act = useAction();
  const [seen, setSeen] = useState(active);
  if (active && !seen) setSeen(true);
  const [typed, setTyped] = useState("");
  const [q, setQ] = useState("");
  useEffect(() => {
    const id = window.setTimeout(() => setQ(typed.trim()), SEARCH_MS);
    return () => window.clearTimeout(id);
  }, [typed]);
  const list = useApi<MemoryNotes>(seen ? `/api/agents/memories${query({ name: agent, q })}` : null, { keep: true });
  const [open, setOpen] = useState<ReadonlySet<string>>(new Set());
  // 收合、搜尋時不在清單上的，草稿都留著
  const [drafts, setDrafts] = useState<Drafts>({});
  const setDraft = (file: string, change: (now: Draft | undefined) => Draft | undefined) =>
    setDrafts((all) => {
      const { [file]: now, ...rest } = all;
      const next = change(now);
      return next ? { ...rest, [file]: next } : rest;
    });
  useUnsaved(Object.values(drafts).filter(dirty).length);
  const [round, setRound] = useState(0);
  const reload = list.reload;
  const last = useRef(refresh);
  useEffect(() => {
    if (last.current === refresh) return;
    last.current = refresh;
    setDrafts((all) => Object.fromEntries(Object.entries(all).filter(([, d]) => dirty(d))));
    setRound((n) => n + 1);
    reload();
  }, [refresh, reload]);
  const [asking, setAsking] = useState<MemoryNote | null>(null);
  const files = sortNotes(list.data?.files ?? []);
  // 改到一半時檔案不見了 (Agent 刪除)：還看得到草稿
  const lost = q === "" && list.data ? Object.keys(drafts).filter((f) => dirty(drafts[f]) && !files.some((n) => n.file === f)) : [];
  const toggle = (file: string) => {
    const close = open.has(file);
    setOpen((s) => new Set(close ? [...s].filter((f) => f !== file) : [...s, file]));
    if (close && !dirty(drafts[file])) setDraft(file, () => undefined);
  };
  const editor = (file: string) => <NoteEditor key={round} agent={agent} file={file} draft={drafts[file]} onDraft={(d) => setDraft(file, d)} onSaved={reload} />;
  // 搜尋時清單不完整
  const big = q === "" ? files.filter(tooLarge).map((n) => n.file) : [];
  const openStarted = useOpenStarted();
  const mounted = useMounted();
  const [starting, setStarting] = useState(false);
  const tidy = () => {
    setStarting(true);
    void act
      .run(async () => {
        await api("/api/agents/memory/backup", { method: "POST", body: { name: agent } });
        const r = await api<ChatStarted>("/api/chats/start", { method: "POST", body: { agent, text: tidyMemoryPrompt(big) } });
        openStarted(r.id, mounted());
      })
      .then(() => setStarting(false));
  };
  const index = asking?.file === MEMORY_INDEX;
  return (
    <section className="dsec" aria-label="記憶">
      <h2 className="ag-h">
        記憶 {list.data && <span className="ag-h-n">{files.length}</span>} <InfoTip id="ag-memory-help" text={HELP} label="記憶的說明" />
        {big.length > 0 && (
          <>
            <span className="sp" />
            <Btn className="sm" busy={starting} disabled={act.busy} onClick={tidy}>
              請 Agent 整理
            </Btn>
          </>
        )}
      </h2>
      {(typed !== "" || files.length > 0) && <SearchBox className="am-search" value={typed} onChange={setTyped} onSubmit={() => setQ(typed.trim())} placeholder="搜尋檔名或內容" />}
      {act.error && <InlineError error={act.error} />}
      {list.error !== null && <LoadFailed error={list.error} onRetry={reload} />}
      {seen && !list.data && list.error === null && <Waiting text="讀取記憶中" />}
      {list.data && files.length === 0 && <p className="dim">{q === "" ? "這個 Agent 還沒有記下任何事" : "找不到符合的記憶"}</p>}
      <ul className="am-list">
        {files.map((n) => {
          const big = tooLarge(n);
          const on = open.has(n.file);
          return (
            <li key={n.file}>
              <div className="am-row">
                <button type="button" className="am-name" aria-expanded={on} onClick={() => toggle(n.file)}>
                  <Icon name={on ? "down" : "next"} />
                  <span className="am-main">
                    <span>
                      <Txt className="mono" value={n.file} />
                      {big && <span className="tag warn">太大</span>}
                      {dirty(drafts[n.file]) && <span className="tag">未儲存</span>}
                    </span>
                    {n.file !== MEMORY_INDEX && n.about !== "" && <Txt className="dim" value={n.about} />}
                    {big && n.file === MEMORY_INDEX && <span className="am-cut">只會載入前 200 行或 25 KiB，後面的 Agent 看不到</span>}
                    {n.hits.map((h) => (
                      <span key={h.line} className="am-hit">
                        第 {h.line} 行：
                        <Txt value={h.text} />
                      </span>
                    ))}
                  </span>
                  <span className="am-side">
                    <span className={big ? "warn" : undefined}>{sizeText(n.file, n, n.readable)}</span>
                    <When ts={n.modified_ms} />
                  </span>
                </button>
                <button type="button" className="icon-btn" aria-label={`刪除 ${clean(n.file)}`} title="刪除" disabled={act.busy} onClick={() => setAsking(n)}>
                  <Icon name="x" />
                </button>
              </div>
              {on && (n.readable ? editor(n.file) : <p className="dim am-edit">讀不到內容：超過 256 KiB，或不是一般的文字檔。只能刪除</p>)}
            </li>
          );
        })}
        {lost.map((f) => (
          <li key={f}>
            <div className="am-row">
              <span>
                <Txt className="mono" value={f} /> <span className="tag warn">檔案已經不在</span>
              </span>
            </div>
            {editor(f)}
          </li>
        ))}
      </ul>
      {list.data?.more && <p className="dim">記憶超過 500 個檔案，只列出前 500 個</p>}
      <Confirm
        message={asking && `刪除 ${clean(asking.file)}？`}
        facts={[
          index ? ["其他記憶", "檔案還在，但 Agent 不會知道有它們"] : ["刪除後", "新的 session 不會再讀到；MEMORY.md 裡指到它的項目一併移除"],
          asking?.readable === false ? ["無法復原", "讀不到內容，沒有備份"] : ["備份", `留在 ~/.uran/backups/memory/${clean(agent)}/，可以自己複製回去`],
          ...(host !== null ? ([["manager", "同一份記憶要在待辦收下，才會跟著刪除"]] as const) : synced ? ([["其他主機", "同步後一併刪除；那台剛好改過的會留著"]] as const) : []),
        ]}
        title="刪除記憶"
        confirmLabel="刪除"
        danger
        onCancel={() => setAsking(null)}
        onConfirm={() => {
          const n = asking!;
          setAsking(null);
          void act
            .run(async () => {
              await api("/api/agents/memory/delete", { method: "POST", body: { name: agent, file: n.file, base: n.sha256 } });
              setDraft(n.file, () => undefined);
              // 指到它的項目也從目錄移除了：沒在改的目錄重新讀取
              setDrafts((all) => (dirty(all[MEMORY_INDEX]) ? all : Object.fromEntries(Object.entries(all).filter(([f]) => f !== MEMORY_INDEX))));
              setRound((r) => r + 1);
            }, `已刪除 ${clean(n.file)}`)
            .then(reload);
        }}
      />
      <MessageBar error={null} notice={act.notice} />
    </section>
  );
}
