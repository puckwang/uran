// 排程頁 (#/schedules，docs/web/schedules.md)：定期排程與盯 MR 的清單、新增、修改、暫停、立即執行；Agent 提出的在這裡啟用。

import { useState, type ReactNode } from "react";

import type { AgentView, ScheduleView } from "../api/types";
import { AddDialog, type Errors } from "../components/AddDialog";
import { AgentName } from "../components/AgentAvatar";
import { useDirtyClose } from "../components/DirtyClose";
import { HostPick } from "../components/HostBar";
import { Icon } from "../components/Icon";
import { POLL } from "../components/OverviewContext";
import { Select } from "../components/Select";
import { Btn, Confirm, Dot, Empty, Field, GridCount, LoadBar, MessageBar, SelectField } from "../components/ui";
import { scheduleNote } from "../lib/coreText";
import { shortTime } from "../lib/format";
import { apiOn, HERE, HostChoice, HostField, hostKey, hostOf, HostScope, HostTag, ItemScope, useHost, useHostApi, useHref, useMerged, useMerging, type HostName, type OnHost } from "../lib/hosts";
import { checkSchedule, cronText, EMPTY_SCHEDULE, formOf, FREQS, lastChat, lastOf, scheduleBody, sortSchedules, stateOf, watchText, WEEKDAYS, type ScheduleForm } from "../lib/schedules";
import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";
import { Refd, RefText } from "../components/RefText";

const HELP = {
  time: "主機的當地時間。主機睡眠或 uran 沒執行時不會跑。",
  cron: "分 時 日 月 星期，用空白分開。星期 0 與 7 都是星期日。\n例：*/30 9-18 * * 1-5 為平日 9 到 18 點每 30 分鐘。\n日與星期都有限制時，符合一個就執行。",
  text: "每次執行時送給 Agent。開新對話時，它看不到之前的內容，要寫完整。最多 8 KiB。",
};

/** `host`：修改的排程在哪一台；新增時在對話框選 */
type Editing = { id: number | null; from: ScheduleForm; host: HostName };

export function Schedules() {
  const scope = useHost();
  const merging = useMerging();
  const href = useHref();
  const { data, error, initial, refreshing, reload } = useMerged<ScheduleView>("/api/schedules", { ...POLL, keep: true });
  const act = useAction();
  const [edit, setEdit] = useState<Editing | null>(null);
  // Agent 提出的：啟用前先看到要執行的內容
  const [enabling, setEnabling] = useState<OnHost<ScheduleView> | null>(null);
  const [removing, setRemoving] = useState<OnHost<ScheduleView> | null>(null);
  const rows = sortSchedules(data ?? []);
  const send = (s: OnHost<ScheduleView>, action: "pause" | "resume" | "run" | "remove", done: string) =>
    void act.run(() => apiOn(hostOf(scope, s))("/api/schedules/act", { method: "POST", body: { id: s.id, action } }), done).then(reload);
  const now = Date.now();
  // 看全部時，確認前寫出是哪一台的
  const onHost = (s: OnHost<ScheduleView>): [string, string][] => (merging ? [["主機", hostOf(scope, s) ?? HERE]] : []);
  return (
    <div className="page">
      <div className="title">
        <h1>排程</h1>
        <HostPick at="title" />
        <span className="sp" />
        <Btn primary onClick={() => setEdit({ id: null, from: EMPTY_SCHEDULE, host: scope })}>
          <Icon name="add" />
          新增排程
        </Btn>
      </div>
      <MessageBar error={act.error ?? error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <LoadBar on={refreshing && !initial} />
      <div className="tablewrap">
        <table className="grid sc-t">
          <thead>
            <tr>
              <th>名稱</th>
              <th>Agent</th>
              <th>時間</th>
              <th>狀態</th>
              <th>下一次</th>
              <th>上一次</th>
              <th className="up-acts-h">操作</th>
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 && <Empty cols={7} loading={initial} error={data === null ? error : null} onRetry={reload} />}
            {rows.map((s) => {
              const name = clean(s.title);
              const state = stateOf(s);
              const last = lastOf(s);
              const chat = lastChat(s);
              const watch = watchText(s);
              const host = hostOf(scope, s);
              return (
                <ItemScope key={hostKey(s.host, s.id)} of={s}>
                  <tr>
                    <td className="sc-name">
                      {watch === null ? (
                        <button type="button" className="linkbtn" onClick={() => setEdit({ id: s.id, from: formOf(s), host })}>
                          {name}
                        </button>
                      ) : (
                        <a href={href({ page: "chats", id: s.chat ?? "", host })} title={clean(s.text)}>
                          {name}
                        </a>
                      )}
                      {s.by_agent && <span className="tag up-tag">Agent 建立</span>} <HostTag host={s.host} />
                    </td>
                    <td>
                      <AgentName name={s.agent} />
                    </td>
                    <td>{watch ?? cronText(s.cron ?? "")}</td>
                    <td>
                      <Dot tone={state.tone}>{state.label}</Dot>
                    </td>
                    <td className="nowrap">{s.next_ms === null ? <span className="dim">-</span> : shortTime(s.next_ms, now)}</td>
                    <td className="sc-last">
                      {last === null ? (
                        <span className="dim">{watch !== null && s.last_ms !== null ? `${shortTime(s.last_ms, now)} 喚醒` : "-"}</span>
                      ) : (
                        <>
                          <Dot tone={last.tone}>{chat !== null ? <a href={href({ page: "chats", id: chat, host })}>{last.label}</a> : last.label}</Dot>
                          {s.last_ms !== null && <span className="dim"> {shortTime(s.last_ms, now)}</span>}
                        </>
                      )}
                      {s.note !== null && (
                        <div className="dim sc-note">
                          <RefText value={scheduleNote(s.note)} />
                        </div>
                      )}
                    </td>
                    <td className="up-act">
                      <span className="up-acts">
                        {s.state === "active" ? (
                          <Btn className="sm" aria-label={`暫停 ${name}`} paused={act.busy} onClick={() => send(s, "pause", `已暫停 ${name}`)}>
                            暫停
                          </Btn>
                        ) : (
                          <Btn className="sm" primary={s.state === "proposed"} aria-label={`啟用 ${name}`} paused={act.busy} onClick={() => (s.state === "proposed" ? setEnabling(s) : send(s, "resume", `已啟用 ${name}`))}>
                            啟用
                          </Btn>
                        )}
                        {s.state !== "proposed" && watch === null && (
                          <Btn className="sm" aria-label={`立即執行 ${name}`} title="立即執行" paused={act.busy} onClick={() => send(s, "run", `幾秒內開始 ${name}`)}>
                            <Icon name="play" size={14} />
                          </Btn>
                        )}
                        <Btn className="sm" aria-label={`刪除 ${name}`} paused={act.busy} onClick={() => setRemoving(s)}>
                          刪除
                        </Btn>
                      </span>
                    </td>
                  </tr>
                </ItemScope>
              );
            })}
          </tbody>
        </table>
      </div>
      <GridCount n={rows.length} />
      <Confirm
        message={removing ? `刪除排程「${clean(removing.title)}」？` : null}
        title="刪除排程"
        confirmLabel="確認刪除"
        facts={[...(removing ? onHost(removing) : []), ["之後", removing?.kind === "watch" ? "MR 有變動時不再喚醒對話" : "不再執行；已經開的對話留著"]]}
        onCancel={() => setRemoving(null)}
        onConfirm={() => {
          if (removing) send(removing, "remove", `已刪除 ${clean(removing.title)}`);
          setRemoving(null);
        }}
      />
      <Confirm
        message={enabling ? `啟用 ${clean(enabling.agent)} 提出的排程「${clean(enabling.title)}」？` : null}
        title="啟用排程"
        confirmLabel="確認啟用"
        facts={
          enabling
            ? [
                ...onHost(enabling),
                ["時間", watchText(enabling) ?? cronText(enabling.cron ?? "")],
                ["對話", enabling.kind === "watch" ? "喚醒提出的那段對話，每天最多次數依設定" : enabling.same_chat ? "接續上一次的對話" : "每次開新對話"],
                ["內容", <pre className="pre ap-full" aria-label="內容" tabIndex={0}><Refd text={clean(enabling.text)} of={enabling} /></pre>],
              ]
            : []
        }
        onCancel={() => setEnabling(null)}
        onConfirm={() => {
          if (enabling) send(enabling, "resume", `已啟用 ${clean(enabling.title)}`);
          setEnabling(null);
        }}
      />
      {edit && (
        <DialogScope key={edit.id ?? "new"} edit={edit}>
          <EditDialog
            edit={edit}
            onClose={() => setEdit(null)}
            onSaved={(title) => {
              act.setNotice(edit.id === null ? `已新增 ${title}` : `已儲存 ${title}`);
              reload();
            }}
          />
        </DialogScope>
      )}
    </div>
  );
}

/** 修改在排程自己的那一台；新增時先選主機 */
const DialogScope = ({ edit, children }: { edit: Editing; children: ReactNode }) => (edit.id === null ? <HostChoice>{children}</HostChoice> : <HostScope host={edit.host}>{children}</HostScope>);

function EditDialog({ edit, onClose, onSaved }: { edit: Editing; onClose: () => void; onSaved: (title: string) => void }) {
  const api = useHostApi();
  const agents = useApi<AgentView[]>("/api/agents", POLL).data;
  const [form, setForm] = useState(edit.from);
  const [errors, setErrors] = useState<Errors>({});
  const [saved, setSaved] = useState(false);
  const set = <K extends keyof ScheduleForm>(k: K, v: ScheduleForm[K]) => setForm((f) => ({ ...f, [k]: v }));
  const names = (agents ?? []).map((a) => a.name);
  // 新增時預設第一個 Agent (換主機後那台沒有選過的時也是)；修改時留著原本的 (已刪除的也列出來，才看得到要換)
  const agent = form.agent !== "" && (edit.id !== null || agents === null || names.includes(form.agent)) ? form.agent : (names[0] ?? "");
  const options = agent === "" || names.includes(agent) ? names : [agent, ...names];
  const full = { ...form, agent };
  const dirty = !saved && JSON.stringify(form) !== JSON.stringify(edit.from);
  const title = edit.id === null ? "新增排程" : "修改排程";
  const { close, ask } = useDirtyClose({ dirty, title, onClose });
  return (
    <>
      <AddDialog
        open
        title={title}
        submitLabel={edit.id === null ? "新增" : "儲存"}
        large
        onClose={() => (saved ? onClose() : close())}
        errors={errors}
        setErrors={setErrors}
        validate={() => checkSchedule(full)}
        send={async () => {
          await api("/api/schedules/save", { method: "POST", body: scheduleBody(full, edit.id) });
          setSaved(true);
          onSaved(clean(form.title));
          onClose();
        }}
      >
        <Field label="名稱" error={errors.title} htmlFor="sc-title">
          <input id="sc-title" name="title" aria-invalid={errors.title ? true : undefined} value={form.title} onChange={(e) => set("title", e.target.value)} autoComplete="off" />
        </Field>
        <HostField />
        <SelectField name="agent" label="Agent" error={errors.agent} value={agent} options={options.map((n) => ({ value: n, label: clean(n) }))} onChange={(v) => set("agent", v)} />
        <Field label="頻率" error={form.freq === "custom" ? undefined : errors.cron} help={HELP.time}>
          <span className="sc-when">
            <Select name="freq" label="頻率" value={form.freq} options={FREQS} onChange={(v) => setForm((f) => ({ ...f, freq: v }))} />
            {form.freq === "weekly" && <Select name="weekday" label="星期" value={form.weekday} options={WEEKDAYS.map((d, i) => ({ value: String(i), label: `星期${d}` }))} onChange={(v) => set("weekday", v)} />}
            {form.freq === "hourly" && (
              <label className="sc-min">
                第 <input name="minute" aria-invalid={errors.cron ? true : undefined} className="num" inputMode="numeric" maxLength={2} aria-label="第幾分" value={form.minute} onChange={(e) => set("minute", e.target.value)} autoComplete="off" /> 分
              </label>
            )}
            {(form.freq === "daily" || form.freq === "weekdays" || form.freq === "weekly") && <input name="time" type="time" aria-invalid={errors.cron ? true : undefined} aria-label="時間" value={form.time} onChange={(e) => set("time", e.target.value)} />}
          </span>
        </Field>
        {form.freq === "custom" && (
          <Field label="cron" error={errors.cron} help={HELP.cron} htmlFor="sc-cron">
            <input id="sc-cron" name="cron" aria-invalid={errors.cron ? true : undefined} className="mono" maxLength={120} value={form.cron} onChange={(e) => set("cron", e.target.value)} spellCheck={false} autoCapitalize="none" autoComplete="off" />
          </Field>
        )}
        <Field label="內容" error={errors.text} help={HELP.text} htmlFor="sc-text">
          <textarea id="sc-text" name="text" aria-invalid={errors.text ? true : undefined} rows={6} value={form.text} onChange={(e) => set("text", e.target.value)} />
        </Field>
        <fieldset className="radios">
          <legend className="field-l">對話</legend>
          <label>
            <input type="radio" name="chat" checked={!form.sameChat} onChange={() => set("sameChat", false)} />
            每次開新對話 (留最近 3 段，較舊的自動封存)
          </label>
          <label>
            <input type="radio" name="chat" checked={form.sameChat} onChange={() => set("sameChat", true)} />
            接續上一次的對話
          </label>
        </fieldset>
        <label className="sc-check">
          <input type="checkbox" checked={form.catchUp} onChange={(e) => set("catchUp", e.target.checked)} />
          錯過時補跑一次
        </label>
      </AddDialog>
      {ask}
    </>
  );
}
