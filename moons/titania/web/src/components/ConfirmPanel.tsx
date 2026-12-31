// 追認的側欄 (docs/web/confirmations.md)：Agent 先做的決定，逐筆同意、改成別的作法或之後再說。
// 掛在 Shell，任何頁面都能打開；打到一半的「修改」存在 lib/chatDrafts，關閉、換頁後還在。

import { apiOn, hostKey, hostPath, HostTag, ItemScope, useHost, useHref, type OnHost } from "../lib/hosts";
import { useEffect, useMemo, useRef, useState } from "react";

import type { AgentView, ConfirmationView } from "../api/types";
import { chatDraft, setChatDraft, takeChatDraft, useChatDraft } from "../lib/chatDrafts";
import { canChange, CHANGE_MAX, checkAnswer, WAITING_UNKNOWN, closeConfirmations, countOpen, drafted, draftOf, groupConfirmations, openConfirmations, tabOf, useConfirmations, useConfirmPanel, type ConfirmGroup, type ConfirmTab } from "../lib/confirmations";
import { errorText } from "../lib/coreText";

import { ADOPTED, KINDS } from "../lib/inbox";
import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";
import { nfc } from "../lib/validate";
import { AgentAvatar } from "./AgentAvatar";
import { Context, Facts, pickText } from "./Decision";
import { Icon } from "./Icon";
import { Waiting } from "./Orbit";
import { Btn, Dialog, Dot, InlineError, LoadFailed, MessageBar, RiskNote, SelectField, TabList, tabId, Txt, When, type ToastLink } from "./ui";
import { Refd, RefText } from "./RefText";

const PANEL = "cf-body";
type Act = "agree" | "later" | "reopen";

const DONE: Record<string, { text: string; tone: "ok" | "run" | "off" }> = {
  agreed: { text: "已同意", tone: "ok" },
  changed: { text: "已改", tone: "run" },
  withdrawn: { text: "已撤回", tone: "off" },
};

const cardId = (c: OnHost<ConfirmationView>) => `cf-${hostKey(c.host, c.id).replace("/", "-")}`;
const isFocus = (c: OnHost<ConfirmationView>, f: { id: number; host: string | null }) => c.id === f.id && (c.host ?? null) === f.host;

function Card({ c, busy, focused, onAct, onDraft, onPick }: { c: OnHost<ConfirmationView>; busy: boolean; focused: boolean; onPick: (c: OnHost<ConfirmationView>, other: string) => void; onAct: (c: readonly OnHost<ConfirmationView>[], a: Act) => void; onDraft: () => void }) {
  const [text, setText] = useChatDraft(draftOf(c.id, c.host));
  const [editing, setEditing] = useState(false);
  const input = useRef<HTMLTextAreaElement>(null);
  // 送出、送不出去或取消後收起輸入框，看得到上次寫的
  useEffect(() => setEditing(false), [c.state, c.answer, c.note]);
  const open = canChange(c) && (editing || text !== "");
  const name = clean(c.question);
  const done = DONE[c.state];
  const err = text === "" ? null : checkAnswer(text);
  return (
    <li className={focused ? "cf-card on" : "cf-card"} id={cardId(c)} tabIndex={-1} aria-label={name}>
      <h4>
        <RefText value={c.question} of={c} />
      </h4>
      <ItemScope of={c}>
      <Facts c={c} busy={busy} onPick={canChange(c) && !open ? (o) => onPick(c, o) : undefined}>
        {c.answer !== null && !open && (
          <div>
            <dt>改成</dt>
            <dd className="cf-ans"><Refd text={c.answer} /></dd>
          </div>
        )}
        {c.note !== null && (
          <div>
            <dt>{c.state === "withdrawn" ? "撤回原因" : "沒有送出"}</dt>
            <dd className={c.state === "withdrawn" ? undefined : "c-bad"}>
              <RefText value={errorText(c.note) ?? c.note} />
            </dd>
          </div>
        )}
      </Facts>
      <Context c={c} />
      </ItemScope>
      <p className="cf-meta">
        #{c.id} · <When ts={c.created_ms} />
        {c.times > 1 && <> · 問過 {c.times} 次</>}
        {c.untrusted && (
          <span className="tag warn" title="這段對話處理過不受信任的內容，文字可能受它影響">
            ⚠ 不受信任
          </span>
        )}
        {done && <Dot tone={done.tone}>{done.text}</Dot>}
        {c.state === "sending" && <Dot tone="run">等這段對話的回合結束、核准處理完就送出</Dot>}
      </p>
      <div className="cf-acts">
        {(c.state === "open" || c.state === "later") && (
          <Btn className="sm" disabled={busy} aria-label={`同意：${name}`} onClick={() => onAct([c], "agree")}>
            同意
          </Btn>
        )}
        {canChange(c) && (
          <Btn
            className={open ? "sm on" : "sm"}
            aria-expanded={open}
            aria-label={`修改：${name}`}
            onClick={() => {
              if (open && text === "") return setEditing(false);
              // 沒送出去的留著上次寫的
              if (text === "" && c.answer !== null) {
                setText(c.answer);
                onDraft();
              }
              setEditing(true);
              requestAnimationFrame(() => input.current?.focus());
            }}
          >
            修改
          </Btn>
        )}
        {c.state === "open" && (
          <Btn className="sm" disabled={busy} aria-label={`之後再說：${name}`} onClick={() => onAct([c], "later")}>
            之後再說
          </Btn>
        )}
        {(c.state === "later" || c.state === "sending" || c.state === "withdrawn") && (
          <Btn className="sm" disabled={busy} aria-label={`${c.state === "later" ? "移回未回答" : c.state === "sending" ? "取消送出" : "找回"}：${name}`} onClick={() => onAct([c], "reopen")}>
            {c.state === "later" ? "移回未回答" : c.state === "sending" ? "取消送出" : "找回"}
          </Btn>
        )}
      </div>
      {c.route === "none" && c.state !== "changed" && c.state !== "withdrawn" && <p className="cf-hint">原對話不能再送，不受信任的也不能帶進新對話：只留紀錄</p>}
      {open && (
        <>
          <textarea
            ref={input}
            className="cf-input"
            rows={2}
            value={text}
            aria-label={`改成：${name}`}
            aria-invalid={err !== null || undefined}
            placeholder="改成什麼"
            onChange={(e) => {
              setText(e.target.value);
              onDraft();
            }}
          />
          {err !== null && (
            <span className="field-e" role="alert">
              {err}
            </span>
          )}
        </>
      )}
    </li>
  );
}

/** 送出前要先說明的：取消封存，或選 Agent 開新對話 */
function RouteDialog({ items, agents, busy, onClose, onSend }: { items: OnHost<ConfirmationView>[] | null; agents: readonly string[]; busy: boolean; onClose: () => void; onSend: (items: OnHost<ConfirmationView>[], agent: string | null) => void }) {
  const first = items?.[0];
  const fresh = first?.route === "new";
  const own = first && agents.includes(first.agent) ? first.agent : (agents[0] ?? "");
  const [picked, setPicked] = useState<string | null>(null);
  useEffect(() => setPicked(null), [items]);
  const agent = picked ?? own;
  const verb = first?.chat_state === "closed" ? "取消封存" : "重新開啟";
  return (
    <Dialog open={first !== undefined} title={fresh ? "帶進新對話" : `${verb}並送出`} onClose={onClose}>
      <div className="dialog-b">
        {first && (
          <RiskNote
            tone="plain"
            headline={fresh ? "原對話已刪除或不能再送。選一個 Agent，帶著這幾筆開新對話。" : first.chat_state === "closed" ? "這段對話已封存，送出會先取消封存。" : "這段 Thread 的任務已取消，送出會先重新開啟。"}
            facts={[
              ["對話", clean(first.title)],
              ["修改", `${items!.length} 筆`],
              ...(first.reopens_task !== null ? ([["任務", `#${first.reopens_task} 已結束，一併重新開啟`]] as [string, string][]) : []),
            ]}
          />
        )}
        {fresh && <SelectField name="agent" label="Agent" value={agent} options={agents.map((a) => ({ value: a, label: clean(a) }))} onChange={setPicked} />}
      </div>
      <div className="dialog-f">
        <Btn primary busy={busy} disabled={fresh && agent === ""} onClick={() => items && onSend(items, fresh ? agent : null)}>
          {fresh ? "開新對話並送出" : `${verb}並送出`}
        </Btn>
        <button type="button" className="btn" onClick={onClose}>
          取消
        </button>
      </div>
    </Dialog>
  );
}

/** `current`：目前頁面的對話；`cover`：蓋滿畫面 */
export function ConfirmPanel({ current, cover }: { current: string | null; cover: boolean }) {
  const href = useHref();
  const { list, error, reload } = useConfirmations();
  const { focus } = useConfirmPanel();
  const [tab, setTab] = useState<ConfirmTab>("open");
  const act = useAction();
  const [, redraw] = useState(0);
  const [asking, setAsking] = useState<OnHost<ConfirmationView>[] | null>(null);
  const [made, setMade] = useState<ToastLink | null>(null);
  const agents = (useApi<AgentView[]>(asking?.[0]?.route === "new" ? hostPath(asking[0].host, "/api/agents") : null).data ?? []).filter((a) => a.configured).map((a) => a.name);
  const title = useRef<HTMLHeadingElement>(null);
  const all = useMemo(() => list ?? [], [list]);

  // 開啟時焦點移進側欄，關閉時回到開啟前的元素
  useEffect(() => {
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    title.current?.focus({ preventScroll: true });
    return () => {
      if (opener?.isConnected && (document.activeElement === document.body || document.activeElement === null)) opener.focus();
    };
  }, []);
  // 指定的那一筆：切到它的分頁並捲到它 (資料可能晚一點才到)
  const shown = useRef<object | null>(null);
  const target = focus && all.find((c) => isFocus(c, focus));
  useEffect(() => {
    if (!focus || !target || shown.current === focus) return;
    if (tabOf(target) !== tab) return setTab(tabOf(target));
    shown.current = focus;
    const el = document.getElementById(cardId(target));
    el?.scrollIntoView({ block: "nearest" });
    el?.focus({ preventScroll: true });
  }, [focus, target, tab]);

  const { here, others } = groupConfirmations(all, tab, current);
  const later = all.filter((c) => c.state === "later").length;
  const run = (fn: () => Promise<unknown>, done?: string) => {
    setMade(null);
    return act.run(fn, done).then((ok) => {
      reload();
      return ok;
    });
  };
  // 一次送出的都屬於同一段對話 (含它的 Thread)，也就在同一台
  const send = (items: readonly OnHost<ConfirmationView>[], action: Act) => void run(() => apiOn(items[0]!.host ?? null)("/api/confirmations/act", { method: "POST", body: { ids: items.map((c) => c.id), action } }));
  /** 同一段對話的修改一次送出；送不出去時草稿還原 */
  const change = async (items: OnHost<ConfirmationView>[], agent: string | null) => {
    if (act.busy) return;
    const first = items[0]!;
    const body = { items: items.map((c) => ({ id: c.id, text: nfc(chatDraft(draftOf(c.id, c.host))) })), reopen: first.route === "reopen", ...(agent === null ? {} : { agent }) };
    const restore = items.map((c) => takeChatDraft(draftOf(c.id, c.host)));
    let to = "";
    const ok = await run(
      async () => {
        to = (await apiOn(first.host ?? null)<{ chat: string }>("/api/confirmations/change", { method: "POST", body })).chat;
      },
      agent === null ? `${items.length} 筆修改會在這段對話的下一個回合送出` : "已開新對話，修改會送到那裡",
    );
    if (!ok) restore.forEach((r) => r());
    else if (agent !== null) setMade({ label: "開啟對話", href: href({ page: "chats", id: to, host: first.host ?? null }) });
    setAsking(null);
  };
  const ask = (items: OnHost<ConfirmationView>[]) => {
    if (items[0]!.route === "send") void change(items, null);
    else setAsking(items);
  };
  /** 改用其他作法：寫成修改後送出 (取消時留在輸入框) */
  const pick = (c: OnHost<ConfirmationView>, other: string) => {
    if (act.busy) return;
    setChatDraft(draftOf(c.id, c.host), pickText(other));
    redraw((n) => n + 1);
    ask([c]);
  };

  const group = (g: ConfirmGroup, head: boolean) => {
    const all = drafted(g.items);
    const ready = all.slice(0, CHANGE_MAX);
    const bad = ready.some((c) => checkAnswer(chatDraft(draftOf(c.id, c.host))) !== null);
    const c = g.items[0]!;
    return (
      <section key={g.chat} className="cf-group" aria-label={clean(c.title)}>
        {head && (
          <div className="cf-from">
            <AgentAvatar name={c.agent} size="sm" />
            {c.path.length > 1 && <Icon name="branch" size={12} />}
            {c.chat_state === null ? (
              <span className="cf-from-t">
                <Txt value={c.title} /> <span className="dim">(已刪除)</span>
              </span>
            ) : (
              <a className="cf-from-t" href={href({ page: "chats", id: g.chat, host: c.host ?? null })}>
                <Txt value={c.title} />
              </a>
            )}
            {c.chat_state === "closed" && <span className="dim">已封存</span>}
            <HostTag host={c.host} />
          </div>
        )}
        <ul className="cf-list">
          {g.items.map((x) => (
            <Card key={hostKey(x.host, x.id)} c={x} busy={act.busy} focused={focus !== null && isFocus(x, focus)} onAct={send} onDraft={() => redraw((n) => n + 1)} onPick={pick} />
          ))}
        </ul>
        {ready.length > 0 && (
          <div className="cf-send">
            <Btn className="sm" primary busy={act.busy} disabled={bad} onClick={() => ask(ready)}>
              {all.length > ready.length ? `先送出前 ${ready.length} 筆修改 (共 ${all.length} 筆)` : `送出 ${ready.length} 筆修改`}
            </Btn>
          </div>
        )}
      </section>
    );
  };
  // 全部同意：只含畫面上列出、沒寫過修改的 (含沒送出去、取消送出的)
  const agreeable = here.flatMap((g) => g.items).filter((c) => c.state === "open" && c.answer === null && chatDraft(draftOf(c.id, c.host)) === "");
  const n = (gs: ConfirmGroup[]) => gs.reduce((s, g) => s + g.items.length, 0);
  const open = countOpen(list);

  return (
    <aside
      id="cf-panel"
      className={cover ? "cf cover" : "cf"}
      aria-label="待追認"
      onKeyDown={(e) => {
        // 打字中 (含注音組字) 的 Esc 不關閉
        if (e.key !== "Escape" || e.defaultPrevented || e.nativeEvent.isComposing || e.target instanceof HTMLTextAreaElement || document.querySelector("dialog[open]")) return;
        // 旁邊開著的任務、MR 不跟著關
        e.preventDefault();
        closeConfirmations();
      }}
    >
      <div className="cf-h">
        <h2 ref={title} tabIndex={-1}>
          {KINDS.confirm.name} {open > 0 && <span className="num">{open}</span>}
        </h2>
        <button type="button" className="icon-btn" aria-label="關閉待追認" title="關閉" onClick={closeConfirmations}>
          <Icon name="x" />
        </button>
      </div>
      <TabList
        label="待追認的分類"
        items={[
          { key: "open" as const, label: `未回答${open > 0 ? ` ${open}` : ""}` },
          { key: "later" as const, label: `之後再說${later > 0 ? ` ${later}` : ""}` },
          { key: "done" as const, label: "已處理" },
        ]}
        current={tab}
        onPick={setTab}
        panel={PANEL}
        className="tabs cf-tabs"
        tabClass={(on) => (on ? "tab on" : "tab")}
      />
      <MessageBar error={act.error} notice={act.notice} link={made} onClose={act.error ? () => act.setError(null) : undefined} />
      <div id={PANEL} className="cf-b" role="tabpanel" aria-labelledby={tabId(PANEL, tab)}>
        {list === null && (error !== null ? <LoadFailed error={error} onRetry={reload} /> : <Waiting text="讀取追認中" />)}
        {list !== null && <InlineError error={error} onRetry={reload} />}
        {list !== null && here.length + others.length === 0 && (
          <div className="empty">{tab === "open" ? "沒有待追認的事" : tab === "later" ? "沒有留到之後的" : "還沒有處理過的"}</div>
        )}
        {here.length > 0 && (
          <>
            <div className="cf-sec">
              <h3>
                這段對話 <span className="num">{n(here)}</span>
              </h3>
              {tab === "open" && agreeable.length > 0 && (
                <Btn className="sm" disabled={act.busy} title="同意這段對話目前列出、還沒寫修改的。這只接受作法，不是核准" onClick={() => send(agreeable, "agree")}>
                  全部同意
                </Btn>
              )}
            </div>
            {here.map((g) => group(g, g.chat !== current))}
          </>
        )}
        {others.length > 0 && (
          <>
            {current !== null && (
              <div className="cf-sec">
                <h3>
                  其他對話 <span className="num">{n(others)}</span>
                </h3>
              </div>
            )}
            {others.map((g) => group(g, true))}
          </>
        )}
      </div>
      <RouteDialog items={asking} agents={agents} busy={act.busy} onClose={() => setAsking(null)} onSend={(items, agent) => void change(items, agent)} />
    </aside>
  );
}

/** 提醒最多列幾筆 */
const REMIND = 5;

/** 核准 push、開 MR 與 merge 前：還沒回答的待追認 (只提醒，不擋) */
export function ConfirmReminder({ items }: { items: readonly OnHost<ConfirmationView>[] | null }) {
  const host = useHost();
  if (items === null) return <p className="dim">{WAITING_UNKNOWN}</p>;
  if (items.length === 0) return null;
  return (
    <div className="cf-remind" role="note">
      <strong>還有 {items.length} 筆待追認</strong>
      <ul>
        {items.slice(0, REMIND).map((c) => (
          <li key={c.id}>
            <RefText value={c.question} of={c} /> <span className="dim">{ADOPTED}</span> <RefText value={c.chose} of={c} />
            {c.state === "sending" && <span className="c-warn">，你要改成別的作法，還沒送到</span>}
          </li>
        ))}
        {items.length > REMIND && <li className="dim">另外 {items.length - REMIND} 筆</li>}
      </ul>
      <Btn className="sm" onClick={() => openConfirmations(items[0]!.id, items[0]!.host ?? host)}>
        先看追認
      </Btn>
    </div>
  );
}
