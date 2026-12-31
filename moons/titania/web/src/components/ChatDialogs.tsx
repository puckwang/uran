// 任務的「立即開始」(任務面板，docs/web/chats.md「開始」)：Agent、開一段新對話或接續 idle 的對話；成功後開啟那段對話。
// 「交給其他 Agent」(失敗、取消的任務)：先重新排入，再由選的 Agent 立即開始 (只用既有的 requeue 與 chats/start)。
// 新對話不是對話框：在對話頁的「新對話」畫面輸入第一句 (pages/Chats.tsx)。

import { useHostApi, useHref } from "../lib/hosts";
import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { ApiError } from "../api/client";
import { FileReadError } from "../lib/attachments";
import type { AgentView, ChatList, ChatStarted, TaskDetail, TaskView } from "../api/types";
import { announce } from "../lib/announce";
import { resumable } from "../lib/chat";
import { errorText } from "../lib/coreText";
import { query } from "../lib/format";
import { queueNames } from "../lib/modes";

import { originLinks, sourceLabel } from "../lib/taskList";
import { clean } from "../lib/text";
import { useApi } from "../lib/useApi";
import { POLL } from "./OverviewContext";
import { Btn, Dialog, InlineError, RiskNote, SelectField, Txt } from "./ui";
import { RefText } from "./RefText";

/** 設定好的 Agent 名稱 (讀到之前為 `null`)、讀取的錯誤與重試 */
export function useAgentList(): { names: string[] | null; error: string | null; reload: () => void } {
  const { data, error, reload } = useApi<AgentView[]>("/api/agents", POLL);
  return { names: data ? data.filter((a) => a.configured).map((a) => a.name) : null, error, reload };
}

/** 沒有可以指定任務的 Agent (`name`：任務已指派的那個沒有開)：原因與設定的連結 */
export function NoQueueAgent({ name = null, other = false }: { name?: string | null; other?: boolean }) {
  const href = useHref();
  return (
    <span className="field-e" role="status">
      {name !== null ? `${clean(name)} 沒有開任務佇列` : other ? "沒有其他 Agent 開著任務佇列" : "沒有 Agent 開著任務佇列"}：<a href={href({ page: "settings", section: "modes" })}>設定 → 工作模式</a>
    </span>
  );
}

/** 不受信任的任務開始前的確認：來源與標題，勾選後才能開始 (不預先勾選) */
function UntrustedCheck({ task, checked, onChange }: { task: TaskView; checked: boolean; onChange: (v: boolean) => void }) {
  const { data } = useApi<TaskDetail>(`/api/tasks/${task.id}/events`);
  const links = originLinks(data);
  return (
    <>
      <RiskNote
        headline="這個任務不受信任：建立者不在信任名單，內容可能誘導 Agent。"
        facts={[
          [
            "來源",
            <>
              <RefText value={sourceLabel(task, null)} />
              {links.map((l) => (
                <span key={l.href}>
                  {" · "}
                  <a href={l.href} target="_blank" rel="noopener noreferrer">
                    {l.label}
                  </a>
                </span>
              ))}
            </>,
          ],
          ["標題", <RefText value={task.title} />],
          ["開始後", "內容只當資料；遇到權限詢問一律拒絕"],
        ]}
      />
      <label className="check">
        <input type="checkbox" name="untrusted_ok" checked={checked} onChange={(e) => onChange(e.target.checked)} />
        我看過來源與內容，仍要開始
      </label>
    </>
  );
}

/** 不是 ApiError 的在瀏覽器就失敗 (請求沒送出，network 看不到)：附上原因 */
export const errText = (e: unknown): string => {
  if (e instanceof ApiError) return errorText(e.message) ?? e.message;
  if (e instanceof FileReadError) return e.message;
  return e instanceof Error && e.message !== "" ? `請求失敗：${e.message}` : "請求失敗";
};

/** 元件是否還在畫面上 (請求完成時判斷使用者是否已離開) */
export function useMounted(): () => boolean {
  const ref = useRef(false);
  useEffect(() => {
    ref.current = true;
    return () => {
      ref.current = false;
    };
  }, []);
  return useCallback(() => ref.current, []);
}

/** 對話已開始：還在原處時開啟它；已離開或取消時不換頁，以通知附連結 */
export function useOpenStarted(): (id: string, here: boolean) => void {
  const href = useHref();
  return (id, here) => {
    const to = href({ page: "chats", id });
    if (here) window.location.hash = to;
    else announce({ notice: "已開始對話", link: { href: to, label: "開啟對話" } });
  };
}

/** 立即開始 (`queued` 的任務)：Agent (任務已指定時固定)、開一段新對話或接續它的一段 idle 對話 */
export function StartTaskDialog({ task, onClose }: { task: TaskView | null; onClose: () => void }) {
  return (
    <Dialog open={task !== null} title={task ? `立即開始 #${task.id}` : "立即開始"} onClose={onClose} wide>
      {task && <StartTaskForm task={task} onClose={onClose} />}
    </Dialog>
  );
}

/** 交給其他 Agent (`failed`、`cancelled` 的任務)：選原本以外的 Agent，重新排入後立即開始；開始失敗時任務留在佇列 (`onFailed`：重新讀取)，再按開始不再重新排入 */
export function HandoffDialog({ task, onClose, onFailed }: { task: TaskView | null; onClose: () => void; onFailed: () => void }) {
  return (
    <Dialog open={task !== null} title={task ? `交給其他 Agent #${task.id}` : "交給其他 Agent"} onClose={onClose} wide>
      {task && <StartTaskForm task={{ ...task, agent: null, assignee: null }} exclude={task.agent} requeueId={task.id} onRequeued={onFailed} onClose={onClose} />}
    </Dialog>
  );
}

const NEW = "";

function StartTaskForm({ task, onClose, exclude = null, requeueId = null, onRequeued }: { task: TaskView; onClose: () => void; exclude?: string | null; requeueId?: number | null; onRequeued?: () => void }) {
  const openStarted = useOpenStarted();
  const api = useHostApi();
  const list = useApi<AgentView[]>("/api/agents", POLL);
  // 只有開著任務佇列的能開始任務 (core 也檢查)
  const queue = list.data ? queueNames(list.data) : null;
  const names = (queue ?? []).filter((n) => n !== exclude);
  const chats = useApi<ChatList>(`/api/chats${query({ status: "open" })}`);
  const [picked, setPicked] = useState("");
  // 已指派的只有那個 Agent 能開始
  const fixed = task.agent ?? task.assignee ?? null;
  const off = queue !== null && (fixed === null ? names.length === 0 : !queue.includes(fixed));
  const [trusted, setTrusted] = useState(false);
  const blocked = off || (task.untrusted && !trusted);
  const agent = fixed ?? (names.includes(picked) ? picked : (names[0] ?? ""));
  const choices = resumable(chats.data?.chats ?? [], agent);
  const [resume, setResume] = useState(NEW);
  const chatId = choices.some((c) => c.id === resume) ? resume : NEW;
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const mounted = useMounted();
  /** 已重新排入 (開始失敗後再按時不再排入) */
  const queued = useRef(false);
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (agent === "" || busy || blocked) return;
    setBusy(true);
    setErr(null);
    let requeued = false;
    try {
      if (requeueId !== null && !queued.current) {
        await api(`/api/tasks/${requeueId}/requeue`, { method: "POST" });
        queued.current = true;
        requeued = true;
      }
      const body = { agent, task_id: task.id, ...(chatId === NEW ? {} : { chat_id: chatId }), ...(task.untrusted ? { untrusted_ok: true } : {}) };
      const r = await api<ChatStarted>("/api/chats/start", { method: "POST", body });
      const here = mounted();
      if (here) onClose();
      openStarted(r.id, here);
    } catch (x) {
      const why = errText(x);
      const msg = requeued ? `已重新排入，但無法開始：${why}` : why;
      if (mounted()) setErr(msg);
      else announce({ error: msg });
      if (requeued) onRequeued?.();
    } finally {
      setBusy(false);
    }
  };
  return (
    <form onSubmit={(e) => void submit(e)} noValidate>
      <div className="dialog-b">
        {fixed === null ? (
          <SelectField name="agent" label="Agent" value={agent} options={names.map((n) => ({ value: n, label: n }))} onChange={setPicked} />
        ) : (
          <p className="dialog-msg">
            Agent <strong>{clean(fixed)}</strong>
          </p>
        )}
        {off && <NoQueueAgent name={fixed} other={exclude !== null} />}
        <fieldset className="radios">
          <legend className="field-l">對話</legend>
          <label>
            <input type="radio" name="chat" checked={chatId === NEW} onChange={() => setResume(NEW)} />
            開一段新對話
          </label>
          {choices.map((c) => (
            <label key={c.id}>
              <input type="radio" name="chat" checked={chatId === c.id} onChange={() => setResume(c.id)} />
              {`接續「${clean(c.title)}」`}
            </label>
          ))}
        </fieldset>
        {chats.data === null && <InlineError error={chats.error} onRetry={chats.reload} />}
        {list.data === null && <InlineError error={list.error} onRetry={list.reload} />}
        {task.untrusted && <UntrustedCheck task={task} checked={trusted} onChange={setTrusted} />}
        {err && (
          <span className="field-e" role="alert">
            <Txt value={err} />
          </span>
        )}
      </div>
      <div className="dialog-f">
        <Btn type="submit" primary busy={busy} disabled={agent === "" || blocked}>
          {requeueId !== null && !queued.current ? "重新排入並開始" : "開始"}
        </Btn>
        <Btn onClick={onClose}>取消</Btn>
      </div>
    </form>
  );
}
