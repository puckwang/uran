// 設定 → Claude (使用者層級的 CLAUDE.md、settings.json：卡片預覽，整頁編輯) 與 Mirror (GitLab repo 的共用 mirror，唯讀)

import { useState } from "react";
import { api } from "../api/client";
import type { AgentFileKind, ClaudeItem, ClaudeView, MirrorView } from "../api/types";
import { ClaudeAddDialog } from "../components/ClaudeAddDialog";
import { FILE_TITLE, RiskyConfirm, useClaudeFile } from "../components/ClaudeFile";
import { ClaudeLayers } from "../components/ClaudeLayers";
import { Icon } from "../components/Icon";
import { Btn, Cmd, Confirm, InfoTip, LIVE_HELP, CmdBar, DetailTitle, Empty, LoadBar, MessageBar, Txt } from "../components/ui";
import { firstLines } from "../lib/approvals";
import { shortSource, updateDraft, type UpdateDraft } from "../lib/claudeAdd";
import { formatMs } from "../lib/format";
import { go, href } from "../lib/router";
import { formatBytes } from "../lib/usage";
import { useAction, useApi } from "../lib/useApi";

const NOTE: Record<AgentFileKind, string> = {
  memory: "所有 Environment 共用的使用者層級規則 (~/.uran/claude/CLAUDE.md)。",
  settings: "所有 Environment 共用的 Claude Code 設定 (~/.uran/claude/settings.json)。hooks、permissions、env、apiKeyHelper 等高風險的欄位需要確認。",
};
/** 卡片上的預覽行數 */
const PREVIEW_LINES = 8;
const BACK = href({ page: "settings", section: "claude" });

/** 設定 → Claude：兩個檔案的預覽，編輯在整頁 */
function ClaudeCard({ file, text }: { file: AgentFileKind; text: string }) {
  const { head, more } = firstLines(text, PREVIEW_LINES);
  const to = href({ page: "claudeFile", file });
  return (
    <section className="fcard cl-card" aria-label={FILE_TITLE[file]}>
      <h3>
        {FILE_TITLE[file]} <InfoTip id={`cl-help-${file}`} text={`${NOTE[file]} ${LIVE_HELP}`} label={`${FILE_TITLE[file]} 的說明`} />
      </h3>
      <div className="cl-body">
        {text.trim() === "" ? <p className="mute cl-empty">(空白)</p> : <pre className="pre cl-pre">{head}{more ? "\n…" : ""}</pre>}
        <div className="ag-actions">
          <a className="btn pri" href={to} aria-label={`編輯 ${FILE_TITLE[file]}`}>
            <Icon name="doc" />
            編輯
          </a>
        </div>
      </div>
    </section>
  );
}

/** 種類的顯示名稱 (key 的第一段) */
const KIND_LABEL: Record<string, string> = {
  skills: "Skill",
  rules: "Rule",
  commands: "Command",
  agents: "Subagent",
  "output-styles": "Output style",
  hooks: "Hook",
  plugins: "Plugin",
};

/** CLI 的加入方式 (主機上的路徑只能在終端機加入) */
const CLI_EXAMPLES = [
  "uran claude add github:<owner>/<repo>@<commit SHA>/skills/<名稱>",
  "uran claude add gitlab:<group>/<project>@<commit SHA>/plugins/<名稱>",
  "uran claude add ~/my-skills/review",
];

/** 設定 → Claude：已加入的 Skill、Rule、Plugin 等；新增 (GitHub、範圍內的 GitLab，預覽後確認) 與移除 */
function ClaudeItems({ items, onChanged }: { items: ClaudeItem[]; onChanged: () => void }) {
  const [adding, setAdding] = useState(false);
  const [updating, setUpdating] = useState<UpdateDraft | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);
  const act = useAction();
  const remove = (item: string) =>
    void act.run(async () => {
      await api("/api/settings/claude/remove", { method: "POST", body: { item } });
      onChanged();
    }, `已移除 ${item}；下次 uran start 生效`);
  return (
    <section className="fcard cl-card" aria-label="Skill、Rule 與 Plugin">
      <h3>
        Skill、Rule 與 Plugin{" "}
        <InfoTip id="cl-help-items" text="所有 Agent 共用 (~/.uran/claude/，容器內唯讀)。新增與更新 (換 commit SHA) 都先列出內容再確認；含 hook 或 MCP server 的要看過內容並輸入來源的 repo 名稱。加入、移除都在下次 uran start 生效 (與上面兩個檔案不同)。" label="Skill、Rule 與 Plugin 的說明" />
      </h3>
      <div className="cl-body">
        <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
        {items.length === 0 ? (
          <p className="mute cl-empty">尚未加入</p>
        ) : (
          <ul className="cl-items">
            {items.map((it) => {
              const [kind, ...rest] = it.key.split("/");
              const draft = updateDraft(it);
              return (
                <li key={it.key}>
                  <span className="chip">{(kind && KIND_LABEL[kind]) ?? kind}</span>
                  <Txt className="mono" value={rest.join("/")} />
                  {it.source && (
                    <span className="mono mute cl-src" title={`來源：${it.source}`}>
                      <Txt value={shortSource(it.source)} />
                    </span>
                  )}
                  <span className="mute">
                    {it.files} 個檔案 · {formatBytes(it.bytes)}
                  </span>
                  {draft && (
                    <button type="button" className="icon-btn" aria-label={`更新 ${it.key}`} title="更新 (換 commit SHA)" disabled={act.busy} onClick={() => setUpdating(draft)}>
                      <Icon name="refresh" />
                    </button>
                  )}
                  <button type="button" className="icon-btn" aria-label={`移除 ${it.key}`} title="移除" disabled={act.busy} onClick={() => setRemoving(it.key)}>
                    <Icon name="x" />
                  </button>
                </li>
              );
            })}
          </ul>
        )}
        <div className="ag-actions">
          <Btn primary onClick={() => setAdding(true)}>
            <Icon name="add" />
            新增
          </Btn>
        </div>
        <details className="cl-cli">
          <summary>在終端機加入 (主機上的資料夾只能用 CLI 加入)</summary>
          <pre className="pre cl-pre" aria-label="加入的指令">{CLI_EXAMPLES.join("\n")}</pre>
          <p className="mute cl-empty">移除：uran claude remove &lt;種類&gt;/&lt;名稱&gt;</p>
        </details>
      </div>
      <ClaudeAddDialog
        open={adding}
        onClose={() => setAdding(false)}
        onAdded={(item) => {
          act.setNotice(`已加入 ${item}；下次 uran start 生效`);
          onChanged();
        }}
      />
      <ClaudeAddDialog
        key={updating?.item ?? ""}
        open={updating !== null}
        update={updating}
        onClose={() => setUpdating(null)}
        onAdded={(item) => {
          act.setNotice(`已更新 ${item}；下次 uran start 生效`);
          onChanged();
        }}
      />
      <Confirm
        message={removing === null ? null : `移除 ${removing}？`}
        title="移除"
        confirmLabel="移除"
        danger
        facts={[["生效", "下次 uran start"]]}
        onCancel={() => setRemoving(null)}
        onConfirm={() => {
          const item = removing;
          setRemoving(null);
          if (item) remove(item);
        }}
      />
    </section>
  );
}

export function ClaudeSettings() {
  const { data, error, reload } = useApi<ClaudeView>("/api/settings/claude");
  return (
    <>
      <MessageBar error={error} />
      <div className="form" aria-busy={!data || undefined}>
        {data && (
          <>
            <ClaudeCard file="memory" text={data.memory} />
            <ClaudeCard file="settings" text={data.settings} />
            <ClaudeItems items={data.items ?? []} onChanged={reload} />
          </>
        )}
      </div>
    </>
  );
}

/** 設定 → Claude → CLAUDE.md 或 settings.json (整頁編輯) */
export function ClaudeFilePage({ file }: { file: AgentFileKind }) {
  const { data, error, reload } = useApi<ClaudeView>("/api/settings/claude");
  return (
    <div className="page">
      <DetailTitle icon="gear" parent="設定" parentHref={href({ page: "settings", section: "general" })} more={[{ label: "Claude", href: BACK }]} title={FILE_TITLE[file]} />
      <MessageBar error={error} />
      {!data && !error && (
        <div className="detail">
          <span className="skel skel-line" aria-hidden="true" />
        </div>
      )}
      {data && <ClaudeFileEditor file={file} text={data[file]} onSaved={reload} />}
    </div>
  );
}

function ClaudeFileEditor({ file, text, onSaved }: { file: AgentFileKind; text: string; onSaved: () => void }) {
  const s = useClaudeFile({ file, text, path: "/api/settings/claude/save", onSaved });
  return (
    <>
      <CmdBar>
        <Cmd icon="check" label="儲存" busy={s.act.busy} disabled={!s.dirty} onClick={() => void s.save()} />
        <Cmd icon="x" label="取消" disabled={s.act.busy} onClick={() => go({ page: "settings", section: "claude" })} />
      </CmdBar>
      <MessageBar error={s.act.error} notice={s.act.notice ? `${s.act.notice}；新的 session 立即生效` : null} onClose={s.act.error ? () => s.act.setError(null) : undefined} />
      <div className="detail cl-full" aria-label={FILE_TITLE[file]} role="region">
        <InfoTip id={`cl-full-help-${file}`} text={`${NOTE[file]} ${LIVE_HELP}`} label={`${FILE_TITLE[file]} 的說明`} />
        <ClaudeLayers file={file} scope="global" />
        <div className="field cl-field">
          <textarea className="mono cl-area" name={file} aria-label={FILE_TITLE[file]} value={s.draft} spellCheck={false} autoCapitalize="none" onChange={(e) => s.setDraft(e.target.value)} />
          {s.err && (
            <span className="field-e" role="alert">
              <Txt value={s.err} />
            </span>
          )}
        </div>
      </div>
      <RiskyConfirm s={s} impact="套用到所有 Environment 的 Agent" />
    </>
  );
}

export function Mirrors() {
  const { data, error, initial, refreshing, reload } = useApi<MirrorView[]>("/api/mirrors");
  const rows = data ?? [];
  return (
    <>
      <CmdBar>
        <Cmd icon="refresh" label="重新整理" onClick={reload} busy={refreshing} />
      </CmdBar>
      <MessageBar error={error} />
      <LoadBar on={refreshing && !initial} />
      <div className="tablewrap">
        <table className="grid">
          <thead>
            <tr>
              <th className="num">專案 ID</th>
              <th>專案</th>
              <th className="num">大小</th>
              <th>最後 fetch</th>
              <th className="num">Repo</th>
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 && <Empty cols={5} loading={initial} />}
            {rows.map((m) => (
              <tr key={m.project_id}>
                <td className="num">{m.project_id}</td>
                <td className="mono">{m.project ? <Txt value={m.project} /> : <span className="mute">—</span>}</td>
                <td className="num">{formatBytes(m.bytes)}</td>
                <td className="dim">{formatMs(m.fetched_ms)}</td>
                <td className="num">{m.repos}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}
