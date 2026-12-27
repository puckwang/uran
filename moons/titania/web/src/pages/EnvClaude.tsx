// 環境頁的 Claude 設定：環境層的 CLAUDE.md、settings.json、「讓 Agent 修改」與修改後的檢視

import { useHostApi } from "../lib/hosts";
import { editorKind, FileEditor } from "../components/FileEditor";
import { useState } from "react";

import type { AgentFileKind, ClaudeEditView, ClaudeProposal, EnvironmentView } from "../api/types";
import { FILE_TITLE, RiskyConfirm, useClaudeFile } from "../components/ClaudeFile";
import { StaleNote } from "../components/Conflict";
import { ClaudeLayers } from "../components/ClaudeLayers";
import { Icon } from "../components/Icon";
import { BadText, InfoTip, LIVE_HELP, Btn, Confirm, MessageBar, MinutesDialog, Txt } from "../components/ui";
import { canStopEdit, CLAUDE_EDIT_MAX, editPhaseText } from "../lib/claudeEdit";
import { lineDiff, mentionsField, type DiffLine } from "../lib/diff";
import { clean } from "../lib/text";
import { useAction } from "../lib/useApi";

const NOTE: Record<AgentFileKind, string> = {
  memory: "這個環境的所有 Agent 共用，在容器內是 ~/.claude/CLAUDE.md。",
  settings: "與全域的 settings.json 合併成容器內的 ~/.claude/settings.json。\n同一個值以這裡的為準；permissions 的清單合併。\nhooks、permissions、env、apiKeyHelper 等高風險的欄位，儲存前要確認。",
};

/** 一個檔案的編輯 (Agent 修改期間停用) */
function EnvClaudeFile({ env, file, text, at, locked, onSaved }: { env: string; file: AgentFileKind; text: string; at: number; locked: boolean; onSaved: () => void }) {
  const s = useClaudeFile({ file, text, at, path: "/api/environments/claude/save", extra: { name: env }, onSaved });
  const title = FILE_TITLE[file];
  return (
    <section className="ec-file" aria-label={`環境的 ${title}`}>
      <h3 className="ec-h">
        {title} <InfoTip id={`ec-help-${env}-${file}`} text={`${NOTE[file]}\n${LIVE_HELP}`} label={`${title} 的說明`} />
      </h3>
      <ClaudeLayers file={file} scope="environment" env={env} />
      <div className="field">
        <FileEditor
          kind={editorKind(file)}
          className="ec-area"
          name={`env-${file}`}
          label={`環境的 ${title}`}
          rows={file === "memory" ? 14 : 12}
          value={s.draft}
          disabled={locked}
          onChange={s.setDraft}
        />
        {s.stale && !locked && <StaleNote what={title} onReset={s.reset} />}
        {s.err && (
          <span className="field-e" role="alert">
            <Txt value={s.err} />
          </span>
        )}
      </div>
      <div className="ag-actions">
        <span className="sp" />
        <Btn disabled={!s.dirty || s.act.busy || locked} onClick={s.reset}>
          復原
        </Btn>
        <Btn primary busy={s.act.busy} disabled={!s.dirty || locked} onClick={() => void s.save()}>
          儲存 {title}
        </Btn>
      </div>
      <MessageBar error={s.act.error} notice={s.act.notice} onClose={s.act.error ? () => s.act.setError(null) : undefined} />
      <RiskyConfirm s={s} impact={`套用到 ${clean(env)} 的所有 Agent`} />
    </section>
  );
}

/** 前後並排的一段 (變更的行標示；settings.json 中提到高風險欄位的行另外標示) */
function DiffPane({ title, lines, side, risky }: { title: string; lines: DiffLine[]; side: "before" | "after"; risky: readonly string[] }) {
  return (
    <div className={`ec-pane ec-${side}`}>
      <div className="ec-pane-h">{title}</div>
      <pre className="ec-diff mono" aria-label={title}>
        {lines.length === 0 && <span className="mute">(空白)</span>}
        {lines.map((l, i) => {
          const warn = side === "after" && mentionsField(l.text, risky);
          const cls = [l.changed ? (side === "before" ? "del" : "add") : "", warn ? "risky" : ""].filter(Boolean).join(" ");
          return (
            <span key={i} className={cls || undefined}>
              {clean(l.text)}
              {"\n"}
            </span>
          );
        })}
      </pre>
    </div>
  );
}

function DiffBlock({ title, before, after, risky }: { title: string; before: string; after: string; risky: readonly string[] }) {
  const d = lineDiff(before, after);
  return (
    <div className="ec-diffblock" role="group" aria-label={`${title} 的差異`}>
      <h4 className="ec-dh">
        {title} {d.same ? <span className="chip">沒有變更</span> : <span className="chip warn">有變更</span>}
      </h4>
      {!d.same && (
        <div className="ec-panes">
          <DiffPane title="目前" lines={d.before} side="before" risky={risky} />
          <DiffPane title="Agent 修改後" lines={d.after} side="after" risky={risky} />
        </div>
      )}
    </div>
  );
}

/** 待檢視：前後的差異、無法套用的變更、高風險的欄位；捨棄或套用 */
function ReviewPanel({ env, p, busy, onDecide }: { env: EnvironmentView; p: ClaudeProposal; busy: "apply" | "discard" | null; onDecide: (apply: boolean) => void }) {
  const [asking, setAsking] = useState(false);
  const risky = p.risky.map(clean);
  return (
    <section className="ec-review" aria-label="檢視 Agent 的修改">
      <h3 className="ec-h">檢視 Agent 的修改</h3>
      {risky.length > 0 && (
        <div className="lz-warn ec-risky">
          <Icon name="alert" />
          <p>
            高風險的變更：<strong>{risky.join("、")}</strong> (可執行指令、放寬權限或改變環境變數)，請逐行確認。
          </p>
        </div>
      )}
      <DiffBlock title="settings.json" before={env.settings ?? ""} after={p.settings} risky={risky} />
      <DiffBlock title="CLAUDE.md" before={env.memory} after={p.memory} risky={[]} />
      {p.lost.length > 0 && (
        <div className="ec-lost">
          <h4 className="ec-dh">
            無法套用的變更 <InfoTip id="ec-lost-help" text="改到全域的值或其他檔案，環境的設定存不下來，套用時會略過。" label="略過的變更的說明" />
          </h4>
          <ul>
            {p.lost.map((l, i) => (
              <li key={i}>
                <BadText>
                  <Txt value={l} />
                </BadText>
              </li>
            ))}
          </ul>
        </div>
      )}
      <div className="ec-review-f">
        <Btn className="danger" busy={busy === "discard"} disabled={busy !== null} onClick={() => onDecide(false)}>
          捨棄
        </Btn>
        <Btn success busy={busy === "apply"} disabled={busy !== null} onClick={() => (risky.length > 0 ? setAsking(true) : onDecide(true))}>
          套用
        </Btn>
      </div>
      <Confirm
        message={asking ? "這次修改包含高風險的欄位。" : null}
        facts={[
          ["欄位", risky.join("、")],
          ["影響", `套用到 ${clean(env.name)} 的所有 Agent`],
          ["可能", "執行指令、放寬權限或改變環境變數"],
        ]}
        title="套用高風險的修改"
        confirmLabel="確認套用"
        danger
        onCancel={() => setAsking(false)}
        onConfirm={() => {
          setAsking(false);
          onDecide(true);
        }}
      />
    </section>
  );
}

/** 「讓 Agent 修改」的狀態與按鈕 */
function EditControl({ env, edit, act, onStart, onStop }: { env: string; edit: ClaudeEditView | null; act: ReturnType<typeof useAction>; onStart: () => void; onStop: () => void }) {
  const text = edit ? (editPhaseText(edit, Date.now()) ?? clean(edit.phase)) : "關閉";
  return (
    <div className="ec-edit" role="status" aria-label="讓 Agent 修改">
      <span className="ec-edit-k">
        讓 Agent 修改 <InfoTip id="ec-edit-help" text={`期間內，${clean(env)} 的 Agent 可以改自己的 ~/.claude/CLAUDE.md 與 settings.json。\n結束後由你看過差異，再決定要不要套用。`} label="讓 Agent 修改的說明" />
      </span>
      <span className={edit ? `chip ${edit.phase === "review" ? "warn" : "run"}` : "chip"}>{text}</span>
      <span className="sp" />
      {edit === null && (
        <Btn onClick={onStart} disabled={act.busy}>
          開始
        </Btn>
      )}
      {canStopEdit(edit) && (
        <Btn busy={act.busy} onClick={onStop}>
          結束
        </Btn>
      )}
    </div>
  );
}

export function EnvClaude({ env, at, onReload }: { env: EnvironmentView; at: number; onReload: () => void }) {
  const api = useHostApi();
  const edit = env.claude_edit ?? null;
  const act = useAction();
  const [starting, setStarting] = useState(false);
  const [deciding, setDeciding] = useState<"apply" | "discard" | null>(null);
  const stop = () => void act.run(() => api("/api/environments/claude/edit/stop", { method: "POST", body: { name: env.name } }), "已結束；等待 session 結束後收回並檢視").then(onReload);
  const decide = async (apply: boolean) => {
    setDeciding(apply ? "apply" : "discard");
    try {
      await act.run(() => api("/api/environments/claude/review", { method: "POST", body: { name: env.name, apply } }), apply ? "已套用 Agent 的修改" : "已捨棄 Agent 的修改");
    } finally {
      setDeciding(null);
    }
    onReload();
  };
  const locked = edit !== null;
  return (
    <section id="env-sec-claude" tabIndex={-1} className="dsec ec" aria-label="Claude 設定">
      <h2 className="ag-h">Claude 設定</h2>
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <EditControl env={env.name} edit={edit} act={act} onStart={() => setStarting(true)} onStop={stop} />
      {edit?.phase === "review" && edit.proposal && <ReviewPanel env={env} p={edit.proposal} busy={deciding} onDecide={(a) => void decide(a)} />}
      {locked && (
        <p className="hint warn">
          <Icon name="info" size={14} />
          <span>{edit?.phase === "review" ? "先套用或捨棄 Agent 的修改，才能編輯。" : "Agent 修改中。結束並檢視後才能編輯。"}</span>
        </p>
      )}
      <div className="ec-files">
        <EnvClaudeFile env={env.name} file="memory" text={env.memory} at={at} locked={locked} onSaved={onReload} />
        <EnvClaudeFile env={env.name} file="settings" text={env.settings ?? ""} at={at} locked={locked} onSaved={onReload} />
      </div>
      {starting && (
        <MinutesDialog
          open
          title={`讓 Agent 修改 ${clean(env.name)} 的 Claude 設定`}
          max={CLAUDE_EDIT_MAX}
          initial={30}
          confirmLabel="開始"
          startsLater
          risk={{
            headline: `期間內 ${clean(env.name)} 的 agent 可以修改 ~/.claude/CLAUDE.md 與 settings.json。`,
            facts: [
              ["生效時機", "等這個環境沒有 session"],
              ["期間", "下方的分鐘數"],
              ["結束後", "由你檢視差異再決定套用"],
              ["可能的影響", "可加 hook、放寬自己的權限 (managed 與 Agent 的 deny 仍優先)"],
            ],
          }}
          onClose={() => setStarting(false)}
          onSubmit={async (minutes) => {
            await api("/api/environments/claude/edit", { method: "POST", body: { name: env.name, minutes } });
            act.setNotice(`已設定：等 ${clean(env.name)} 沒有 session 後開始 ${minutes} 分鐘`);
            onReload();
          }}
        />
      )}
    </section>
  );
}
