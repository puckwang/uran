// 對話中的待追認 (docs/web/confirmations.md)：Agent 記下的地方直接同意或改；處理完收成一行。其他操作在側欄。

import { useRef, useState } from "react";
import type { ConfirmationView } from "../api/types";
import { chatDraft, takeChatDraft, useChatDraft } from "../lib/chatDrafts";
import { canChange, checkAnswer, draftOf, openConfirmations, useConfirmations } from "../lib/confirmations";
import { apiOn, hostKey, HostTag, useHost, type OnHost } from "../lib/hosts";
import { clean } from "../lib/text";
import { useAction } from "../lib/useApi";
import { nfc } from "../lib/validate";
import { Context, Facts, pickText, Where } from "./Decision";
import { Icon } from "./Icon";
import { Btn, InlineError } from "./ui";
import { RefText } from "./RefText";

export function NotedConfirmation({ id, question, answered }: { id: number; question: string; answered: boolean }) {
  const host = useHost();
  const { list, reload } = useConfirmations();
  const c = answered ? undefined : list?.find((x) => x.id === id && (x.host ?? null) === host);
  if (c && (c.state === "open" || c.state === "later")) return <ConfirmCard c={c} reload={reload} />;
  // 沿用回答過的、處理完的、清單裡已沒有的：一行，點了開側欄
  const text = answered ? "沿用你回答過的" : c?.state === "agreed" ? "已同意" : c?.state === "changed" ? "已改" : c?.state === "sending" ? "等著送出修改" : c?.state === "withdrawn" ? "Agent 撤回" : "記下待追認";
  return (
    <button type="button" className="cf-noted" onClick={() => openConfirmations(id, host)}>
      <Icon name={c?.state === "agreed" || c?.state === "changed" ? "check" : "diamond"} size={12} />
      <span>
        {text}：{c?.answer ? `${question} ${clean(c.answer)}` : question}
      </span>
    </button>
  );
}

/** 一筆還沒回答的 (對話與待辦頁)；`paused`：剛補到這個位置，按鈕先停用；`listed`：在待辦頁，列出來自哪段對話 */
export function ConfirmCard({ c, reload, paused = false, listed = false }: { c: OnHost<ConfirmationView>; reload: () => void; paused?: boolean; listed?: boolean }) {
  const host = useHost();
  const act = useAction();
  const key = draftOf(c.id, host);
  const [text, setText] = useChatDraft(key);
  const [editing, setEditing] = useState(false);
  const input = useRef<HTMLTextAreaElement>(null);
  const open = canChange(c) && c.route === "send" && (editing || text !== "");
  const err = text === "" ? null : checkAnswer(text);
  const name = clean(c.question);
  const post = (path: string, body: unknown) => act.run(() => apiOn(host)(path, { method: "POST", body })).finally(reload);
  const change = (answer: string) => post("/api/confirmations/change", { items: [{ id: c.id, text: answer }], reopen: false });
  const send = async () => {
    const answer = nfc(chatDraft(key));
    const restore = takeChatDraft(key);
    if (!(await change(answer))) restore();
  };
  const pick = (other: string) => {
    if (c.route === "send") return void change(nfc(pickText(other)));
    // 要先取消封存或帶進新對話的：在側欄說明後送出
    setText(pickText(other));
    openConfirmations(c.id, host);
  };
  const untrusted = c.untrusted && (
    <span className="tag warn" title="這段對話處理過不受信任的內容，文字可能受它影響">
      ⚠ 不受信任
    </span>
  );
  return (
    <section className="cf-inline" aria-label={name} data-row={hostKey(host ?? undefined, c.id)}>
      <h4 tabIndex={-1} data-row-focus="">
        <Icon name="diamond" size={14} />
        <RefText value={c.question} of={c} />
      </h4>
      {listed ? (
        <Where c={c}>
          <HostTag host={c.host} />
          {untrusted}
        </Where>
      ) : (
        untrusted && <p>{untrusted}</p>
      )}
      <Facts c={c} busy={act.busy || paused} onPick={canChange(c) && !open ? pick : undefined} />
      <Context c={c} here={!listed} />
      <InlineError error={act.error} />
      {open && (
        <textarea ref={input} className="cf-input" rows={2} value={text} aria-label={`修改：${name}`} aria-invalid={err !== null || undefined} placeholder="改成什麼" onChange={(e) => setText(e.target.value)} />
      )}
      {open && err !== null && (
        <span className="field-e" role="alert">
          {err}
        </span>
      )}
      <div className="cf-inline-f">
        {open ? (
          <>
            <Btn
              className="sm"
              onClick={() => {
                setText("");
                setEditing(false);
              }}
            >
              取消
            </Btn>
            <Btn className="sm" primary busy={act.busy} disabled={text === "" || err !== null} onClick={() => void send()}>
              送出修改
            </Btn>
          </>
        ) : (
          <>
            {canChange(c) && (
              <Btn
                className="sm"
                aria-label={`修改：${name}`}
                onClick={() => {
                  // 要先取消封存或帶進新對話的：在側欄處理
                  if (c.route !== "send") return openConfirmations(c.id, host);
                  setEditing(true);
                  requestAnimationFrame(() => input.current?.focus());
                }}
              >
                修改
              </Btn>
            )}
            <Btn className="sm" busy={act.busy} disabled={paused} aria-label={`同意：${name}`} onClick={() => void post("/api/confirmations/act", { ids: [c.id], action: "agree" })}>
              同意
            </Btn>
          </>
        )}
      </div>
    </section>
  );
}
