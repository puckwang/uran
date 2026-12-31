// 設定 → Claude (使用者層級的 CLAUDE.md、settings.json、status line：卡片預覽，整頁編輯) 與 Mirror (GitLab repo 的共用 mirror，唯讀)

import { useGo, useHostApi, useHref } from "../lib/hosts";
import { editorKind, FileEditor } from "../components/FileEditor";
import { useEffect, useRef, useState } from "react";

import type { AgentFileKind, ClaudeItem, ClaudeUserFile, ClaudeView, MarketItem, MarketView, MirrorView } from "../api/types";
import { ClaudeAddDialog } from "../components/ClaudeAddDialog";
import { FILE_TITLE, RiskyConfirm, useClaudeFile } from "../components/ClaudeFile";
import { StaleNote } from "../components/Conflict";
import { ClaudeLayers } from "../components/ClaudeLayers";
import { Icon } from "../components/Icon";
import { Waiting } from "../components/Orbit";
import { useFeatures } from "../lib/features";
import { Btn, Cmd, Confirm, Field, InfoTip, LIVE_HELP, CmdBar, DetailTitle, Empty, GridCount, LoadBar, LoadFailed, MessageBar, SortTh, Txt, When } from "../components/ui";
import { useSort } from "../lib/sort";
import { firstLines } from "../lib/approvals";
import { MARKET_STATUS, marketSourceError, nameError, shortSource, updateDraft, type UpdateDraft } from "../lib/claudeAdd";

import { formatBytes } from "../lib/usage";
import { useAction, useApi } from "../lib/useApi";
import { usePageDetail } from "../lib/pageTitle";
import { useVolatile } from "../lib/unsaved";
import { clean } from "../lib/text";

const NOTE: Record<AgentFileKind, string> = {
  memory: "所有環境共用，存在 ~/.uran/claude/CLAUDE.md。",
  settings: "所有環境共用，存在 ~/.uran/claude/settings.json。\nhooks、permissions、env、apiKeyHelper 等高風險的欄位，儲存前要確認。",
};
/** status line 的說明 (InfoTip) */
export const STATUSLINE_HELP =
  "終端機底部的狀態列，所有 Agent 共用。填 shell 腳本，印出的第一行就是狀態列，5 秒內要結束。\nstdin 是 Claude Code 的 JSON，例如 model、rate_limits。存在 ~/.uran/claude/hooks/statusline.sh，儲存前要確認。\nsettings.json 有 statusLine 時以它為準。清空後儲存，恢復成模型與配額。";
/** 卡片上的預覽行數 */
const PREVIEW_LINES = 8;
const BACK = { page: "settings", section: "claude" } as const;

/** 設定 → Claude：檔案的預覽，編輯在整頁 */
function ClaudeCard({ file, text }: { file: ClaudeUserFile; text: string }) {
  const href = useHref();
  const { head, more } = firstLines(text, PREVIEW_LINES);
  const to = href({ page: "claudeFile", file });
  return (
    <section className="fcard cl-card" aria-label={FILE_TITLE[file]}>
      <h3>
        {FILE_TITLE[file]}{" "}
        {file === "statusline" ? (
          <InfoTip id="cl-statusline-card" text={STATUSLINE_HELP} label="Status line 的說明" />
        ) : (
          <InfoTip id={`cl-help-${file}`} text={`${NOTE[file]}\n${LIVE_HELP}`} label={`${FILE_TITLE[file]} 的說明`} />
        )}
      </h3>
      <div className="cl-body">
        {text.trim() === "" ? <p className="mute cl-empty">{file === "statusline" ? "(預設：模型與配額)" : "(空白)"}</p> : <pre className="pre cl-pre">{head}{more ? "\n…" : ""}</pre>}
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
  "uran claude add https://github.com/<owner>/<repo>/tree/main/skills/<名稱>",
  "uran claude add gitlab:<group>/<project>:main/plugins/<名稱>",
  "uran claude add <plugin>@<marketplace>",
  "uran claude add ~/my-skills/review",
  "uran claude update <種類>/<名稱>",
];

/** 直接取得預覽的請求 (分支或 marketplace 加入的「更新」、marketplace 的「加入」) */
type Request = NonNullable<Parameters<typeof ClaudeAddDialog>[0]["request"]>;

/** 設定 → Claude：已加入的 Skill、Rule、Plugin 等；新增 (GitHub、範圍內的 GitLab，預覽後確認) 與移除 */
function ClaudeItems({ items, request, setRequest, onChanged }: { items: ClaudeItem[]; request: Request | null; setRequest: (r: Request | null) => void; onChanged: () => void }) {
  const api = useHostApi();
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
        <InfoTip id="cl-help-items" text={"所有 Agent 共用，在容器內唯讀。可貼 GitHub、GitLab 的網址。\n新增與更新都先列出內容再確認。含 hook 或 MCP server 的，還要輸入來源的 repo 名稱。\n加入與移除，都在下次 uran start 生效。"} label="Skill、Rule 與 Plugin 的說明" />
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
                    <span className="mono mute cl-src" title={`來源：${it.source}${it.track ? `\n追蹤：${it.track}` : ""}`}>
                      <Txt value={it.track ?? shortSource(it.source)} />
                    </span>
                  )}
                  <span className="mute">
                    {it.files} 個檔案 · {formatBytes(it.bytes)}
                  </span>
                  {it.track ? (
                    <button
                      type="button"
                      className="icon-btn"
                      aria-label={`更新 ${it.key}`}
                      title={`更新 (重新取得 ${it.track})`}
                      disabled={act.busy}
                      onClick={() => setRequest({ title: `更新 ${it.key}`, path: "/api/settings/claude/update", body: { item: it.key } })}
                    >
                      <Icon name="refresh" />
                    </button>
                  ) : (
                    draft && (
                      <button type="button" className="icon-btn" aria-label={`換 commit：${it.key}`} title="換 commit SHA" disabled={act.busy} onClick={() => setUpdating(draft)}>
                        <Icon name="refresh" />
                      </button>
                    )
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
          <summary>在終端機加入主機上的資料夾</summary>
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
      <ClaudeAddDialog
        key={request ? `${request.path} ${JSON.stringify(request.body)}` : "request"}
        open={request !== null}
        request={request}
        onClose={() => setRequest(null)}
        onAdded={(item) => {
          act.setNotice(`已${request?.path.endsWith("/update") ? "更新" : "加入"} ${item}；下次 uran start 生效`);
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

/** 設定 → Claude：登錄的 marketplace (.claude-plugin/marketplace.json)；瀏覽列出 plugin 與狀態，加入與更新都走預覽確認 */
function Marketplaces({ markets, items, onRequest, onChanged }: { markets: MarketItem[]; items: ClaudeItem[] | undefined; onRequest: (r: Request) => void; onChanged: () => void }) {
  const api = useHostApi();
  const [url, setUrl] = useState("");
  const [name, setName] = useState("");
  useVolatile(url !== "" || name !== "");
  const [err, setErr] = useState<string | null>(null);
  const [view, setView] = useState<MarketView | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);
  const act = useAction();
  const add = () => {
    const e = marketSourceError(url) ?? nameError(name.trim());
    setErr(e);
    if (e) return;
    void act.run(async () => {
      const body: Record<string, string> = { source: url.trim() };
      if (name.trim()) body.name = name.trim();
      const done = await api<{ item: string }>("/api/settings/claude/marketplaces/add", { method: "POST", body });
      setUrl("");
      setName("");
      onChanged();
      return done;
    }, "已登錄 marketplace");
  };
  const [browsing, setBrowsing] = useState<string | null>(null);
  const browse = (market: string) =>
    void act.run(async () => {
      setBrowsing(market);
      setView(null);
      setView(await api<MarketView>("/api/settings/claude/marketplaces/browse", { method: "POST", body: { name: market } }));
    });
  // 加入、更新 plugin 之後 (清單重新載入) 重新瀏覽開著的 marketplace，狀態才會對
  const shown = useRef<string | null>(null);
  shown.current = view?.name ?? null;
  const first = useRef(true);
  useEffect(() => {
    if (first.current) {
      first.current = false;
      return;
    }
    if (shown.current) browse(shown.current);
  }, [items]);
  const remove = (market: string) =>
    void act.run(async () => {
      await api("/api/settings/claude/marketplaces/remove", { method: "POST", body: { name: market } });
      if (view?.name === market) setView(null);
      onChanged();
    }, `已移除 marketplace ${market} (已加入的 plugin 不受影響)`);
  return (
    <section className="fcard cl-card" aria-label="Marketplace">
      <h3>
        Marketplace{" "}
        <InfoTip id="cl-help-market" text={"登錄後，可以瀏覽有哪些 plugin、哪些有新版。加入與更新都先列出內容再確認。\nrepo 要有 .claude-plugin/marketplace.json，在 GitHub 或 GitLab 範圍內。"} label="Marketplace 的說明" />
      </h3>
      <div className="cl-body">
        <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
        {markets.length === 0 ? (
          <p className="mute cl-empty">尚未登錄</p>
        ) : (
          <ul className="cl-items">
            {markets.map((m) => (
              <li key={m.name}>
                <span className="chip">Marketplace</span>
                <Txt className="mono" value={m.name} />
                <span className="mono mute cl-src" title={`來源：${m.source}`}>
                  <Txt value={shortSource(m.source)} />
                </span>
                <Btn disabled={act.busy} busy={act.busy && browsing === m.name} onClick={() => browse(m.name)} aria-label={`瀏覽 ${m.name}`}>
                  瀏覽
                </Btn>
                <button type="button" className="icon-btn" aria-label={`移除 marketplace ${m.name}`} title="移除" disabled={act.busy} onClick={() => setRemoving(m.name)}>
                  <Icon name="x" />
                </button>
              </li>
            ))}
          </ul>
        )}
        {view && (
          <div className="tablewrap" role="region" aria-label={`${view.name} 的 plugin`}>
            <p className="mute">
              <Txt className="mono" value={view.root} />
              {view.description && (
                <>
                  {" · "}
                  <Txt value={view.description} />
                </>
              )}
            </p>
            <table className="grid">
              <thead>
                <tr>
                  <th>Plugin</th>
                  <th>版本</th>
                  <th>狀態</th>
                  <th>說明</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {view.plugins.length === 0 && <Empty cols={5} loading={false} />}
                {view.plugins.map((p) => (
                  <tr key={p.name}>
                    <td className="mono">
                      <Txt value={p.name} />
                    </td>
                    <td className="mono dim">{p.version ? <Txt value={p.version} /> : "—"}</td>
                    <td title={p.reason ?? undefined}>{MARKET_STATUS[p.status] ?? <Txt value={p.status} />}</td>
                    <td className="dim">
                      <Txt value={p.description} />
                    </td>
                    <td>
                      {p.status === "not_installed" && (
                        <Btn primary disabled={act.busy} onClick={() => onRequest({ title: `加入 ${p.name}@${view.name}`, path: "/api/settings/claude/add", body: { source: `${p.name}@${view.name}` } })}>
                          加入
                        </Btn>
                      )}
                      {p.status === "update" && p.item && (
                        <Btn primary disabled={act.busy} onClick={() => onRequest({ title: `更新 ${p.item}`, path: "/api/settings/claude/update", body: { item: p.item! } })}>
                          更新
                        </Btn>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
            <GridCount n={view.plugins.length} label="個 plugin" />
          </div>
        )}
        <form
          className="cl-market-add"
          noValidate
          onSubmit={(e) => {
            e.preventDefault();
            add();
          }}
        >
          <Field label="登錄 marketplace (repo 網址或 github:<owner>/<repo>:<分支>)" error={err}>
            <input name="market" className="mono" value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://github.com/<owner>/<repo>" spellCheck={false} autoCapitalize="none" />
          </Field>
          <Field label="名稱 (選填)">
            <input name="market-name" className="mono" value={name} onChange={(e) => setName(e.target.value)} spellCheck={false} autoCapitalize="none" />
          </Field>
          <div className="ag-actions">
            <Btn type="submit" primary busy={act.busy}>
              <Icon name="add" />
              登錄
            </Btn>
          </div>
        </form>
      </div>
      <Confirm
        message={removing === null ? null : `移除 marketplace ${removing}？`}
        title="移除"
        confirmLabel="移除"
        danger
        facts={[["已加入的 plugin", "保留 (之後不能從 marketplace 更新)"]]}
        onCancel={() => setRemoving(null)}
        onConfirm={() => {
          const m = removing;
          setRemoving(null);
          if (m) remove(m);
        }}
      />
    </section>
  );
}

export function ClaudeSettings() {
  const { data, error, reload } = useApi<ClaudeView>("/api/settings/claude");
  const [request, setRequest] = useState<Request | null>(null);
  if (!data && error !== null) return <LoadFailed error={error} onRetry={reload} />;
  return (
    <>
      <MessageBar error={error} />
      <div className="form" aria-busy={!data || undefined}>
        {!data && !error && <Waiting text="讀取 Claude 設定中" />}
        {data && (
          <>
            <ClaudeCard file="memory" text={data.memory} />
            <ClaudeCard file="settings" text={data.settings} />
            <ClaudeCard file="statusline" text={data.statusline ?? ""} />
            <ClaudeItems items={data.items ?? []} request={request} setRequest={setRequest} onChanged={reload} />
            <Marketplaces markets={data.marketplaces ?? []} items={data.items} onRequest={setRequest} onChanged={reload} />
          </>
        )}
      </div>
    </>
  );
}

/** 設定 → Claude → CLAUDE.md、settings.json 或 status line (整頁編輯) */
export function ClaudeFilePage({ file }: { file: ClaudeUserFile }) {
  const href = useHref();
  const { data, error, at, reload } = useApi<ClaudeView>("/api/settings/claude");
  usePageDetail(FILE_TITLE[file]);
  return (
    <div className="page">
      <DetailTitle parent="設定" parentHref={href({ page: "settings", section: "general" })} more={[{ label: "Claude", href: href(BACK) }]} title={FILE_TITLE[file]} />
      <MessageBar error={data && error} />
      {!data && error !== null && <LoadFailed error={error} onRetry={reload} />}
      {!data && !error && (
        <div className="detail">
          <Waiting text="讀取檔案中" />
        </div>
      )}
      {data && <ClaudeFileEditor file={file} text={data[file] ?? ""} at={at} onSaved={reload} />}
    </div>
  );
}

function ClaudeFileEditor({ file, text, at, onSaved }: { file: ClaudeUserFile; text: string; at: number; onSaved: () => void }) {
  const go = useGo();
  const s = useClaudeFile({ file, text, at, path: "/api/settings/claude/save", onSaved });
  return (
    <>
      <CmdBar>
        <Cmd icon="check" label="儲存" busy={s.act.busy} disabled={!s.dirty} onClick={() => void s.save()} />
        <Cmd icon="x" label="取消" disabled={s.act.busy} onClick={() => go({ page: "settings", section: "claude" })} />
      </CmdBar>
      <MessageBar error={s.act.error} notice={s.act.notice ? `${s.act.notice}；${file === "statusline" ? "狀態列下次更新時生效" : "新的 session 立即生效"}` : null} onClose={s.act.error ? () => s.act.setError(null) : undefined} />
      <div className="detail cl-full" aria-label={FILE_TITLE[file]} role="region">
        {file !== "statusline" && <ClaudeLayers file={file} scope="global" />}
        <div className="field cl-field">
          <span className="field-l">
            內容
            <InfoTip id={`cl-full-help-${file}`} text={file === "statusline" ? STATUSLINE_HELP : `${NOTE[file]}\n${LIVE_HELP}`} label={`${FILE_TITLE[file]} 的說明`} />
          </span>
          <FileEditor kind={editorKind(file)} className="cl-area" name={file} label={FILE_TITLE[file]} value={s.draft} onChange={s.setDraft} />
          {s.stale && <StaleNote what={FILE_TITLE[file]} onReset={s.reset} />}
          {s.err && (
            <span className="field-e" role="alert">
              <Txt value={s.err} />
            </span>
          )}
        </div>
      </div>
      <RiskyConfirm s={s} impact="套用到所有環境的 Agent" />
    </>
  );
}

type MirrorSort = "id" | "project" | "bytes" | "fetched" | "repos";
const mirrorValue = (m: MirrorView, k: MirrorSort) => (k === "id" ? m.project_id : k === "project" ? (m.project === "" ? null : m.project) : k === "bytes" ? m.bytes : k === "fetched" ? (m.fetched_ms ?? null) : m.repos);

const MIRROR_HELP =
  "uran 為每個 GitLab 專案保留一份 mirror，Agent 的 repo 靠它讀取物件。刪除可以釋放空間，下次 clone 會重新下載。\n還有 repo 使用時，先到 Agent 頁刪除登記，再刪除那個 repo 的資料夾。\n最近 10 分鐘內用過的不能刪除。";

export function Mirrors() {
  const api = useHostApi();
  const { data, error, initial, refreshing, reload } = useApi<MirrorView[]>("/api/mirrors");
  const { sort, sorted, onSort } = useSort<MirrorView, MirrorSort>(data, null, mirrorValue);
  const rows = sorted ?? [];
  const act = useAction();
  const [ask, setAsk] = useState<MirrorView | null>(null);
  const [clearing, setClearing] = useState(false);
  const features = useFeatures();
  const name = (m: MirrorView) => (m.project ? clean(m.project) : `#${m.project_id}`);
  return (
    <>
      <CmdBar>
        <Cmd icon="refresh" label="重新整理" onClick={reload} busy={refreshing} />
        {features.ready && !features.off("agent.vm_cache") && <Cmd icon="x" label="清除套件快取" danger disabled={act.busy} onClick={() => setClearing(true)} />}
        <InfoTip id="mirror-help" text={MIRROR_HELP} label="Mirror 的說明" />
      </CmdBar>
      <MessageBar error={(data && error) ?? act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <LoadBar on={refreshing && !initial} />
      <div className="tablewrap">
        <table className="grid">
          <thead>
            <tr>
              <SortTh k="id" label="專案 ID" className="num t-opt-s" sort={sort} onSort={onSort} />
              <SortTh k="project" label="專案" sort={sort} onSort={onSort} />
              <SortTh k="bytes" label="大小" className="num" sort={sort} onSort={onSort} />
              <SortTh k="fetched" label="最後 fetch" className="t-opt-s" sort={sort} onSort={onSort} />
              <SortTh k="repos" label="Repo" className="num t-opt-s" sort={sort} onSort={onSort} />
              <th className="up-acts-h">操作</th>
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 && <Empty cols={6} loading={initial} error={data === null ? error : null} onRetry={reload} />}
            {rows.map((m) => (
              <tr key={m.project_id}>
                <td className="num t-opt-s">{m.project_id}</td>
                <td className="mono t-main">
                  {m.project ? <Txt value={m.project} /> : <span className="mute">—</span>}
                  <span className="t-more-s t-sub">
                    #{m.project_id} · fetch <When ts={m.fetched_ms} /> · {m.repos} 個 repo
                  </span>
                </td>
                <td className="num">{formatBytes(m.bytes)}</td>
                <td className="dim t-opt-s"><When ts={m.fetched_ms} /></td>
                <td className="num t-opt-s">{m.repos}</td>
                <td>
                  <button
                    type="button"
                    className="btn sm"
                    aria-label={`刪除 ${name(m)} 的 mirror`}
                    title={m.repos > 0 ? "有 repo 使用中：先刪除登記" : undefined}
                    disabled={act.busy || m.repos > 0}
                    onClick={() => setAsk(m)}
                  >
                    刪除
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <GridCount n={rows.length} />
      <Confirm
        message={clearing ? "清除全部 Agent 的套件快取？" : null}
        facts={[
          ["清除", "npm、NuGet、pip、uv、Cargo 下載的套件與 Cargo 的編譯中間檔"],
          ["之後", "下次安裝重新下載，下次編譯從頭開始"],
        ]}
        title="清除套件快取"
        confirmLabel="清除"
        danger
        onCancel={() => setClearing(false)}
        onConfirm={() => {
          setClearing(false);
          void act.run(() => api("/api/cache/clear", { method: "POST", body: {} }), "已清除套件快取");
        }}
      />
      <Confirm
        message={ask ? `刪除 ${name(ask)} 的 mirror？` : null}
        facts={[
          ["大小", ask ? formatBytes(ask.bytes) : ""],
          ["之後", "下次 clone 或 checkout 這個專案時重新下載"],
        ]}
        title="刪除 mirror"
        confirmLabel="刪除"
        danger
        onCancel={() => setAsk(null)}
        onConfirm={() => {
          const m = ask;
          setAsk(null);
          if (m) void act.run(() => api("/api/mirrors/delete", { method: "POST", body: { project_id: m.project_id } }), `已刪除 ${name(m)} 的 mirror`).then(reload);
        }}
      />
    </>
  );
}
