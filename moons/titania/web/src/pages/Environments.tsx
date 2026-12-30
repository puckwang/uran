// 環境：Agent 執行的環境 (網域與套件清單、套件請求、容器的生命週期、CLAUDE.md) 與轉送 (容器內 listen 的 port)。
// 清單頁 #/environments；編輯頁 #/environments/<名稱> (新增為 #/environments/_new；Claude 設定在 EnvClaude.tsx)

import { KeysScope, ReadOnlyScope, useCanConfigure, useWhere, useGo, useHost, useHostApi, useHref, useReadOnly } from "../lib/hosts";
import { useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { ApiError } from "../api/client";
import type { EnvironmentSave, EnvironmentView, ForwardStart, ForwardView, ListeningPort } from "../api/types";
import { ForwardAt } from "../components/ForwardAt";
import { Icon } from "../components/Icon";
import { Menu } from "../components/Menu";
import { POLL } from "../components/OverviewContext";
import { SettingsSide } from "./Settings";
import { Btn, Cmd, CmdBar, CmdSep, Confirm, DetailTitle, Dot, Empty, Field, InfoTip, LoadBar, LoadFailed, MessageBar, SelectField, SubNav, Tip, Txt } from "../components/ui";
import { checkName, checkRange, LIST_MODES, liveName, modeText, NAME_MAX, NAME_RULE } from "../lib/fields";
import { ClashConfirm, StaleNote } from "../components/Conflict";
import { ForwardDialog } from "../components/ForwardDialog";
import { RenameDialog } from "../components/RenameDialog";
import { sshLogins, wideAdditions } from "../lib/environments";
import { useFlash, setFlash } from "../lib/flash";
import { defaultHostPort, defaultHttpsName, forwardable, forwardedFrom, forwardName, forwardPeriod, forwardWait, stopBody } from "../lib/forwards";
import { envContainerLabel } from "../lib/labels";
import { ENV_SECTIONS, type EnvSection, type Route } from "../lib/router";
import { splitList } from "../lib/settings";
import { usePageDetail } from "../lib/pageTitle";
import { clean } from "../lib/text";
import { useServerDraft } from "../lib/serverDraft";
import { discardUnsaved } from "../lib/unsaved";
import { useAction, useApi, type ApiState } from "../lib/useApi";
import { EnvClaude } from "./EnvClaude";
import { EnvMcp } from "./EnvMcp";
import { EnvSecretFiles } from "./EnvSecretFiles";
import { EnvSecrets } from "./EnvSecrets";
import { EnvSsh } from "./EnvSsh";
import { EnvComponents, componentsSummary } from "./EnvComponents";
import { checkText, nfc } from "../lib/validate";

const REQUESTS = [
  { value: "approve", label: "建立核准" },
  { value: "deny", label: "拒絕" },
];
const LIFECYCLE = [
  { value: "idle", label: "閒置時停止" },
  { value: "always", label: "一直執行" },
];

const optionText = (opts: readonly { value: string; label: string }[], v: string) => opts.find((o) => o.value === v)?.label ?? clean(v);
const LIST: Route = { page: "environments" };

/** 編輯中的值：清單為多行文字 */
export interface EnvDraft {
  name: string;
  domains_mode: string;
  domains: string;
  packages_mode: string;
  npm: string;
  nuget: string;
  pypi: string;
  package_requests: string;
  lifecycle: string;
  idle_minutes: string;
  memory: string;
}

export const NEW_ENV: EnvDraft = { name: "", domains_mode: "inherit", domains: "", packages_mode: "inherit", npm: "", nuget: "", pypi: "", package_requests: "approve", lifecycle: "idle", idle_minutes: "30", memory: "" };

export const draftOf = (e: EnvironmentSave & { memory: string }): EnvDraft => ({
  name: e.name,
  domains_mode: e.domains_mode,
  domains: e.domains.join("\n"),
  packages_mode: e.packages_mode,
  npm: e.npm.join("\n"),
  nuget: e.nuget.join("\n"),
  pypi: e.pypi.join("\n"),
  package_requests: e.package_requests,
  lifecycle: e.lifecycle,
  idle_minutes: String(e.idle_minutes),
  memory: e.memory,
});

/** 沒有任何項目的清單 (比較的起點) */
const NEW_LISTS = { domains_mode: "inherit", domains: [], packages_mode: "inherit", npm: [], nuget: [], pypi: [] };

/** 清單：最多 500 項，每項 1..=max bytes、不含隱藏字元 */
function checkList(items: string[], max: number): string | null {
  if (items.length > 500) return "最多 500 項";
  for (const x of items) {
    if (new TextEncoder().encode(x).length > max) return `每項最多 ${max} bytes`;
    const e = checkText(x, false);
    if (e) return `${x}：${e}`;
  }
  return null;
}

/** 草稿 → 送出的值；不合格時回各欄位的錯誤 */
export function buildEnvironment(d: EnvDraft): { env: EnvironmentSave } | { errors: Record<string, string> } {
  const errors: Record<string, string> = {};
  const put = (k: string, e: string | null) => {
    if (e) errors[k] = e;
  };
  // 停用的欄位 (繼承全域的清單、不是閒置停止時的分鐘數) 不檢查：不合格的清單不送出，分鐘數用預設值
  const list = (k: "domains" | "npm" | "nuget" | "pypi", max: number, inherit: boolean) => {
    const v = splitList(d[k]);
    const e = checkList(v, max);
    if (!inherit) put(k, e);
    return e ? [] : v;
  };
  const lists = {
    domains: list("domains", 254, d.domains_mode === "inherit"),
    npm: list("npm", 214, d.packages_mode === "inherit"),
    nuget: list("nuget", 214, d.packages_mode === "inherit"),
    pypi: list("pypi", 214, d.packages_mode === "inherit"),
  };
  put("name", checkName(d.name));
  const idleBad = checkRange(d.idle_minutes, 5, 1440) !== null;
  if (d.lifecycle === "idle") put("idle_minutes", idleBad ? "5 到 1440 分鐘" : null);
  put("memory", checkText(nfc(d.memory).replace(/\t/g, " "), true));
  if (Object.keys(errors).length > 0) return { errors };
  return {
    env: {
      name: d.name,
      domains_mode: d.domains_mode,
      ...lists,
      packages_mode: d.packages_mode,
      package_requests: d.package_requests,
      lifecycle: d.lifecycle,
      idle_minutes: idleBad ? Number(NEW_ENV.idle_minutes) : Number(d.idle_minutes),
      memory: nfc(d.memory),
    },
  };
}

// ---------- 清單頁：每個環境的摘要、listen 的 port 與轉送 ----------

/** 環境改名的說明 */
const ENV_RENAME_FACTS = [
  ["跟著改", "使用它的 Agent、轉送、Agent 的 Secret 與檔案、CLAUDE.md 與 settings.json"],
  ["容器", "停止的容器會移除，下次使用時重新建立；/tmp 與背景程序不保留"],
  ["無法改名", "容器在執行、讓 Agent 修改 Claude 設定中，或有待核准的套件請求時"],
] as const;

/** 轉送的說明 (「轉送」標題旁的 ⓘ) */
const FORWARD_HELP =
  "把容器內的 port 轉到這台電腦，讓你從瀏覽器開啟。\n預設用 http://127.0.0.1 加主機的 port 開啟；勾選 HTTPS 時用 https://<名稱>.localhost。\n暫時轉送：到期後停止，可以指定主機的 port，1024 以上。\n永久轉送：重啟後仍會轉送，主機的 port 與容器相同。\nAgent 也能用 request_forward 要求永久轉送，由你在「核准」頁決定。";

/** 永久轉送寫在那一台的設定 */
const onlyThere = (where: string) => `永久轉送寫在設定，${where}`;

type Ask = { kind: "temporary" | "permanent"; port: ListeningPort } | { kind: "stop"; forward: ForwardView } | null;

/** 還沒有資料的清單：讀取中 (骨架) 或讀取失敗 (可重試)；讀到之後兩者都沒有 */
interface Reading {
  loading: boolean;
  error: string | null;
  onRetry: () => void;
}
const readingOf = (a: ApiState<unknown>): Reading => ({ loading: a.initial, error: a.data === null ? a.error : null, onRetry: a.reload });

function PortsTable({ env, ports, reading, forwards, running, onAsk }: { env: string; ports: ListeningPort[]; reading: Reading; forwards: ForwardView[]; running: boolean; onAsk: (a: Ask) => void }) {
  const can = useCanConfigure();
  const where = useWhere();
  return (
    <table className="grid env-ports" aria-label={`${env} 的 port`}>
      <thead>
        <tr>
          <th className="num">Port</th>
          <th>程序</th>
          <th />
        </tr>
      </thead>
      <tbody>
        {ports.length === 0 && (reading.loading || reading.error !== null) && <Empty cols={3} rows={1} {...reading} />}
        {ports.length === 0 && !reading.loading && reading.error === null && (
          <tr>
            <td colSpan={3} className="empty">
              {running ? "沒有 listen 的 port" : "容器沒在執行"}
            </td>
          </tr>
        )}
        {ports.map((p) => {
          // 永久轉送的主機 port 同容器的 port：1024 以上才能永久轉送；暫時轉送可以另外指定主機的 port
          const permanentNo = !can ? onlyThere(where) : forwardable(p.port) ? undefined : "永久轉送的主機 port 同容器的 port，要 1024 以上";
          return (
            <tr key={p.port}>
              <td className="num mono">{p.port}</td>
              <td className="mono dim">{p.process ? <Txt value={p.process} /> : "—"}</td>
              <td className="env-act">
                {forwardedFrom(forwards, p.port) ? (
                  <span className="dim">轉送中</span>
                ) : (
                  <Menu label={`轉送 ${p.environment} 的 ${p.port}`} title="轉送" buttonClass="btn env-fwd-btn" button={<>轉送 <Icon name="down" size={14} /></>}>
                    {({ close }) => (
                      <>
                        <button type="button" role="menuitem" className="menu-item" aria-label={`暫時轉送 ${p.environment} 的 ${p.port}`} onClick={() => {
                            close();
                            onAsk({ kind: "temporary", port: p });
                          }}
                        >
                          暫時轉送
                        </button>
                        <button type="button" role="menuitem" className="menu-item" aria-label={`永久轉送 ${p.environment} 的 ${p.port}`} disabled={permanentNo !== undefined} title={permanentNo} onClick={() => {
                            close();
                            onAsk({ kind: "permanent", port: p });
                          }}
                        >
                          永久轉送
                        </button>
                      </>
                    )}
                  </Menu>
                )}
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

function ForwardsTable({ env, forwards, reading, running, stopping, busy, onStop, onChanged }: { env: string; forwards: ForwardView[]; reading: Reading; running: boolean; stopping: string | null; busy: boolean; onStop: (f: ForwardView) => void; onChanged: () => void }) {
  const can = useCanConfigure();
  const where = useWhere();
  return (
    <table className="grid env-fwds" aria-label={`${env} 的轉送`}>
      <thead>
        <tr>
          <th>網址</th>
          <th className="num">容器 port</th>
          <th>期間</th>
          <th>狀態</th>
          <th />
        </tr>
      </thead>
      <tbody>
        {forwards.length === 0 && (reading.loading || reading.error !== null) && <Empty cols={5} rows={1} {...reading} />}
        {forwards.length === 0 && !reading.loading && reading.error === null && (
          <tr>
            <td colSpan={5} className="empty">
              沒有轉送
            </td>
          </tr>
        )}
        {forwards.map((f) => (
          <tr key={forwardName(f)}>
            <td className="mono">
              <ForwardAt f={f} web onChanged={onChanged} />
            </td>
            <td className="num mono">{f.container_port}</td>
            <td className={f.permanent ? "env-period" : "env-period dim"}>{forwardPeriod(f)}</td>
            <td>
              {f.active ? (
                <Dot tone="ok">轉送中</Dot>
              ) : (
                <span className="env-wait">
                  <span className="chip warn">{forwardWait(running, f.error).label}</span>
                  <Tip tone="info" text={forwardWait(running, f.error).why} />
                </span>
              )}
            </td>
            <td className="env-act">
              <Btn busy={stopping === forwardName(f)} disabled={busy || (!can && f.permanent)} title={!can && f.permanent ? onlyThere(where) : undefined} onClick={() => onStop(f)} aria-label={`停止轉送 ${forwardName(f)}`}>
                停止
              </Btn>
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function EnvCard({ e, ports, portsReading, forwards, forwardsReading, stopping, busy, onAsk, onStop, onChanged }: { e: EnvironmentView; ports: ListeningPort[]; portsReading: Reading; forwards: ForwardView[]; forwardsReading: Reading; stopping: string | null; busy: boolean; onAsk: (a: Ask) => void; onStop: (f: ForwardView) => void; onChanged: () => void }) {
  const href = useHref();
  const c = envContainerLabel(e.container);
  const items: [string, ReactNode][] = [
    ["網域", <>{modeText(e.domains_mode)} <span className="dim">· {e.effective_domains} 個</span></>],
    ["套件", <>{modeText(e.packages_mode)} <span className="dim">· {e.effective_packages} 個</span></>],
    ["環境元件", <Txt value={componentsSummary(e)} />],
    ["套件請求", optionText(REQUESTS, e.package_requests)],
    ...(sshLogins(e).length > 0 ? [["SSH 登入", <Txt className="mono" value={sshLogins(e).join("、")} />] as [string, ReactNode]] : []),
    ["生命週期", e.lifecycle === "idle" ? `閒置 ${e.idle_minutes} 分鐘停止` : optionText(LIFECYCLE, e.lifecycle)],
    [
      "Agent",
      e.agents.length > 0 ? (
        <span className="env-agents">
          {e.agents.map((a) => (
            <a key={a} className="chip env-agent" href={href({ page: "agent", name: a })}>
              {clean(a)}
            </a>
          ))}
        </span>
      ) : (
        <span className="mute">—</span>
      ),
    ],
  ];
  return (
    <section className="dsec env-card" aria-label={`環境 ${clean(e.name)}`}>
      <div className="env-card-h">
        <h2>
          <a href={href({ page: "environment", name: e.name })} className="mono">
            {clean(e.name)}
          </a>
        </h2>
        {e.claude_edit?.phase === "review" && (
          <a className="chip warn" href={href({ page: "environment", name: e.name, section: "claude" })}>
            Claude 設定待檢視
          </a>
        )}
        <Dot tone={c.tone}>{c.text}</Dot>
      </div>
      <dl className="env-sum">
        {items.map(([k, v]) => (
          <div key={k}>
            <dt>{k}</dt>
            <dd>{v}</dd>
          </div>
        ))}
      </dl>
      <div className="env-fwd-g">
        <div>
          <h3 className="ag-h">Listen 的 port</h3>
          <PortsTable env={e.name} ports={ports} reading={portsReading} forwards={forwards} running={e.container === "running"} onAsk={onAsk} />
        </div>
        <div>
          <h3 className="ag-h">
            轉送 <InfoTip id={`env-fwd-${clean(e.name)}`} text={FORWARD_HELP} label="轉送的說明" />
          </h3>
          <ForwardsTable env={e.name} forwards={forwards} reading={forwardsReading} running={e.container === "running"} stopping={stopping} busy={busy} onStop={onStop} onChanged={onChanged} />
        </div>
      </div>
    </section>
  );
}

export function Environments() {
  const api = useHostApi();
  const href = useHref();
  const go = useGo();
  const host = useHost();
  const can = useCanConfigure();
  const envs = useApi<EnvironmentView[]>("/api/environments", POLL);
  const ports = useApi<ListeningPort[]>("/api/forwards/ports", POLL);
  const fwd = useApi<ForwardView[]>("/api/forwards", POLL);
  const act = useAction();
  useFlash(act.setNotice);
  const [ask, setAsk] = useState<Ask>(null);
  const [stopping, setStopping] = useState<string | null>(null);
  const refreshing = envs.refreshing || ports.refreshing || fwd.refreshing;
  const refresh = () => {
    envs.reload();
    ports.reload();
    fwd.reload();
  };
  const start = async (body: ForwardStart) => {
    await api("/api/forwards/start", { method: "POST", body });
    refresh();
  };
  const stop = async (f: ForwardView) => {
    setStopping(forwardName(f));
    try {
      await act.run(() => api("/api/forwards/stop", { method: "POST", body: stopBody(f) }), f.permanent ? `已停止轉送 ${forwardName(f)} 並從設定移除` : `已停止轉送 ${forwardName(f)}`);
    } finally {
      setStopping(null);
    }
    refresh();
  };
  const rows = envs.data ?? [];
  return (
    <div className="page">
      <DetailTitle parent="設定" parentHref={href({ page: "settings", section: "general" })} title="管理環境" />
      <SettingsSide current="environments">
      <CmdBar>
        <Cmd icon="add" label="新增環境" disabled={useReadOnly()} onClick={() => go({ page: "environment", name: null })} />
        <CmdSep />
        <Cmd icon="refresh" label="重新整理" onClick={refresh} busy={refreshing} />
      </CmdBar>
      <MessageBar error={act.error ?? (envs.data && (envs.error ?? ports.error ?? fwd.error))} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <LoadBar on={refreshing && !envs.initial} />
      <div className="page-body">
        {envs.initial && <span className="skel skel-line" aria-hidden="true" />}
        {!envs.data && envs.error !== null && <LoadFailed error={envs.error} onRetry={refresh} />}
        {rows.map((e) => (
          <EnvCard
            key={e.name}
            e={e}
            ports={(ports.data ?? []).filter((p) => p.environment === e.name)}
            portsReading={readingOf(ports)}
            forwards={(fwd.data ?? []).filter((f) => f.environment === e.name)}
            forwardsReading={readingOf(fwd)}
            stopping={stopping}
            busy={act.busy}
            onAsk={setAsk}
            onChanged={fwd.reload}
            onStop={(f) => (f.permanent ? setAsk({ kind: "stop", forward: f }) : void stop(f))}
          />
        ))}
      </div>
      </SettingsSide>
      {(ask?.kind === "temporary" || ask?.kind === "permanent") && (
        // 暫時轉送不改設定：其他主機的也可以
        <ReadOnlyScope on={ask.kind === "permanent" && !can}>
        <ForwardDialog
          port={ask.port}
          permanent={ask.kind === "permanent"}
          name={defaultHttpsName(ask.port.environment, fwd.data ?? [])}
          hostPort={defaultHostPort(ask.port.port, (fwd.data ?? []).filter((f) => !f.https).map((f) => f.port))}
          onClose={() => setAsk(null)}
          onSubmit={async (body, url) => {
            await start(body);
            act.setNotice(host === null ? `${body.permanent ? "已永久轉送" : "已轉送"}到 ${url}` : `${body.permanent ? "已永久轉送" : "已轉送"}，網址在「轉送」`);
          }}
        />
        </ReadOnlyScope>
      )}
      <Confirm
        message={ask?.kind === "stop" ? `停止轉送 ${forwardName(ask.forward)} 並從設定移除？` : null}
        facts={[["之後", "重啟後不再轉送"]]}
        title="停止永久轉送"
        confirmLabel="停止並從設定移除"
        danger
        onCancel={() => setAsk(null)}
        onConfirm={() => {
          if (ask?.kind !== "stop") return;
          const f = ask.forward;
          setAsk(null);
          void stop(f);
        }}
      />
    </div>
  );
}

// ---------- 編輯頁 ----------

function ListField({ label, name, value, error, onChange, rows = 3, disabled = false }: { label: string; name: string; value: string; error?: string; onChange: (v: string) => void; rows?: number; disabled?: boolean }) {
  return (
    <Field label={label} error={disabled ? undefined : error}>
      <textarea name={name} className="mono" rows={rows} value={value} placeholder="一行一項" disabled={disabled} spellCheck={false} autoCapitalize="none" onChange={(e) => onChange(e.target.value)} />
    </Field>
  );
}

function Group({ title, help, id, hidden, children }: { title: string; help?: string; id?: string; hidden?: boolean; children: ReactNode }) {
  return (
    <section id={id} tabIndex={id ? -1 : undefined} hidden={hidden || undefined} className="dsec" aria-label={title}>
      <h2 className="ag-h">
        {title}
        {help && (
          <>
            {" "}
            <InfoTip id={`env-group-help-${title}`} text={help} label={`${title}的說明`} />
          </>
        )}
      </h2>
      {children}
    </section>
  );
}

/** 環境頁左側選單的名稱 */
const ENV_SECTION_LABEL: Record<EnvSection, string> = {
  domains: "網域",
  packages: "套件",
  container: "容器",
  secrets: "Agent 的 Secret",
  mcp: "MCP Server",
  ssh: "SSH 登入",
  components: "環境元件",
  claude: "Claude 設定",
};
/** 表單上的區塊 (其他區塊各自儲存)；儲存時有錯：欄位在哪一個區塊 */
const FORM_SECTIONS: readonly EnvSection[] = ["domains", "packages", "container"];
const FIELD_SECTION: Partial<Record<string, EnvSection>> = { domains: "domains", npm: "packages", nuget: "packages", pypi: "packages", idle_minutes: "container" };

/** 新增 (name 為 null) 或編輯；預設的 default 不可刪除 */
export function EnvironmentPage({ name, section = "domains" }: { name: string | null; section?: EnvSection }) {
  const href = useHref();
  // 輪詢：「讓 Agent 修改」的狀態會隨 session 結束而改變
  const list = useApi<EnvironmentView[]>("/api/environments", POLL);
  const current = name === null ? null : (list.data?.find((e) => e.name === name) ?? null);
  const missing = name !== null && list.data !== null && current === null;
  const title = name === null ? "新增環境" : clean(name);
  usePageDetail(title);
  return (
    <div className="page">
      <DetailTitle parent="設定" parentHref={href({ page: "settings", section: "general" })} more={[{ label: "管理環境", href: href(LIST) }]} title={title} />
      {name !== null && list.initial && (
        <div className="detail">
          <span className="skel skel-line" aria-hidden="true" />
        </div>
      )}
      {missing && (
        <>
          <MessageBar error={`找不到環境 ${name}`} />
          <div className="detail">
            <a href={href(LIST)}>回到環境</a>
          </div>
        </>
      )}
      {name === null && <EnvironmentForm key="_new" initial={NEW_ENV} at={0} isNew names={(list.data ?? []).map((e) => e.name)} agents={[]} onReload={list.reload} reloading={false} />}
      {current && (
        <>
          <EnvironmentForm key={current.name} initial={{ ...draftOf(current), memory: "" }} at={list.at} isNew={false} section={section} agents={current.agents} onReload={list.reload} reloading={list.refreshing}>
            {/* 一直掛著、只隱藏其他的：切換區塊不丟掉填到一半的內容 */}
            <div hidden={section !== "secrets"}>
              <KeysScope>
                <EnvSecrets env={current} onReload={list.reload} />
                <EnvSecretFiles env={current} onReload={list.reload} />
              </KeysScope>
            </div>
            <div hidden={section !== "mcp"}>
              <EnvMcp env={current} onReload={list.reload} />
            </div>
            <div hidden={section !== "ssh"}>
              <KeysScope>
                <EnvSsh env={current} firstKey={(list.data ?? []).every((e) => e.ssh.length === 0)} onReload={list.reload} />
              </KeysScope>
            </div>
            <div hidden={section !== "components"}>
              <EnvComponents env={current} onReload={list.reload} />
            </div>
            <div hidden={section !== "claude"}>
              <EnvClaude env={current} at={list.at} onReload={list.reload} />
            </div>
          </EnvironmentForm>
        </>
      )}
      {name !== null && list.error && !list.data && <LoadFailed error={list.error} onRetry={list.reload} />}
    </div>
  );
}

/** 在別處改過的欄位 (衝突的提示) */
const FIELD_LABEL: Record<keyof EnvDraft, string> = {
  name: "名稱",
  domains_mode: "網域與全域白名單",
  domains: "網域",
  packages_mode: "套件與全域白名單",
  npm: "npm",
  nuget: "NuGet",
  pypi: "PyPI",
  package_requests: "清單外的套件請求",
  lifecycle: "生命週期",
  idle_minutes: "閒置多久停止",
  memory: "CLAUDE.md",
};

/** 衝突時列出的值：選單用選項的名稱 */
function fieldText(k: keyof EnvDraft, v: string): string {
  const options: Partial<Record<keyof EnvDraft, readonly { value: string; label: string }[]>> = { domains_mode: LIST_MODES, packages_mode: LIST_MODES, package_requests: REQUESTS, lifecycle: LIFECYCLE };
  return options[k]?.find((o) => o.value === v)?.label ?? v;
}

/** 新增時所有區塊排在一起；編輯時由左側選單切換 (同 Agent 頁)。children：不在表單上的區塊 */
function EnvironmentForm({ initial, at, isNew, section = "domains", names = [], agents, onReload, reloading, children }: { initial: EnvDraft; at: number; isNew: boolean; section?: EnvSection; /** 新增時：已有的環境 (不能同名，同名會蓋掉它) */ names?: readonly string[]; agents: string[]; onReload: () => void; reloading: boolean; children?: ReactNode }) {
  const api = useHostApi();
  const href = useHref();
  const go = useGo();
  // 沒改過的欄位跟著伺服器 (即時更新)，改過的保留。CLAUDE.md 在下方的 Claude 設定編輯 (既有的環境不送，initial 為空)
  const form = useServerDraft(initial, at);
  const d = form.draft;
  const [errors, showErrors] = useState<Record<string, string>>({});
  // 儲存時有錯：切到出錯的區塊並移到那個欄位
  const box = useRef<HTMLFormElement>(null);
  const [wrong, setWrong] = useState<string | null>(null);
  const setErrors = (e: Record<string, string>) => {
    showErrors(e);
    const field = Object.keys(e)[0];
    const to = field && FIELD_SECTION[field];
    if (!to || isNew) return;
    setWrong(field);
    if (to !== section) go({ page: "environment", name: d.name, section: to });
  };
  useEffect(() => {
    if (wrong === null || FIELD_SECTION[wrong] !== section) return;
    box.current?.querySelector<HTMLElement>(`[name=${wrong}]`)?.focus();
    setWrong(null);
  }, [wrong, section]);
  const [asking, setAsking] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const save = useAction();
  const del = useAction();
  useFlash(save.setNotice);
  const set = (k: keyof EnvDraft) => (v: string) => form.edit({ [k]: v });
  const edited = form.dirty;
  /** 儲存會蓋掉別處的修改：先確認 */
  const [clash, setClash] = useState(false);
  if (clash && form.conflicts.length === 0) setClash(false);
  /** 放寬的項目：先確認 */
  const [wider, setWider] = useState<string[] | null>(null);
  const taken = isNew && names.includes(d.name) ? `已有環境 ${d.name}，請到它的頁面修改` : null;
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const built = buildEnvironment(d);
    if ("errors" in built || taken) setErrors({ ...("errors" in built ? built.errors : {}), ...(taken ? { name: taken } : {}) });
    else if (form.conflicts.length > 0) setClash(true);
    else confirmWider();
  };
  /** 儲存；有放寬的項目時先確認 */
  const confirmWider = () => {
    const [before, after] = [buildEnvironment(initial), buildEnvironment(d)];
    if ("errors" in after) return setErrors(after.errors);
    const wide = wideAdditions("errors" in before ? NEW_LISTS : before.env, after.env);
    if (wide.length > 0) setWider(wide);
    else void send();
  };
  const send = async () => {
    const built = buildEnvironment(d);
    if ("errors" in built) {
      setErrors(built.errors);
      return;
    }
    setErrors({});
    await save.run(async () => {
      try {
        // 既有的環境不送 CLAUDE.md：在下方的 Claude 設定編輯，不以頁面載入時的內容蓋掉
        const { memory, ...rest } = built.env;
        await api("/api/environments/save", { method: "POST", body: isNew ? { ...rest, memory, create: true } : rest });
      } catch (err) {
        // 清單還沒讀到、或另一個分頁同時建立：core 拒絕同名
        if (isNew && err instanceof ApiError && err.message === "name: already exists") {
          setErrors({ name: `已有環境 ${d.name}，請到它的頁面修改` });
          return;
        }
        // 欄位的錯誤顯示在欄位下方；其他的在訊息列
        const field = err instanceof ApiError ? err.field : undefined;
        if (field && field in d) {
          setErrors({ [field]: err instanceof ApiError ? err.message : "請求失敗" });
          return;
        }
        throw err;
      }
      if (isNew) {
        setFlash(`已建立 ${d.name}`);
        discardUnsaved();
        go({ page: "environment", name: d.name }, true);
      } else {
        save.setNotice(`已儲存 ${d.name}`);
        form.saved(d, draftOf({ ...built.env, memory: "" }));
        onReload();
      }
    });
  };
  const remove = () =>
    void del.run(async () => {
      await api("/api/environments/delete", { method: "POST", body: { name: d.name } });
      setFlash(`已刪除 ${d.name}`);
      discardUnsaved();
      go({ page: "environments" });
    });
  const canDelete = !isNew && d.name !== "default";
  // 新增時一律可按；編輯時沒有修改就停用
  const dirty = isNew || edited;
  const hide = (s: EnvSection) => !isNew && section !== s;
  const content = (
      <div className="detail">
        {!isNew && agents.length > 0 && (
          <p className="ag-meta env-agents">
            使用中的 Agent
            {agents.map((a) => (
              <a key={a} className="chip env-agent" href={href({ page: "agent", name: a })}>
                {clean(a)}
              </a>
            ))}
            {canDelete && <Tip tone="info" text="有 Agent 使用時無法刪除" />}
          </p>
        )}
        <form ref={box} aria-label="環境設定" onSubmit={submit} noValidate>
          {isNew && (
            <Group title="基本">
              <Field label="名稱" error={taken ?? errors.name ?? liveName(d.name)} help={NAME_RULE} htmlFor="env-new-name">
                <input id="env-new-name" name="name" className="mono" value={d.name} maxLength={NAME_MAX} onChange={(e) => set("name")(e.target.value)} spellCheck={false} autoCapitalize="none" autoFocus />
              </Field>
            </Group>
          )}
          <Group hidden={hide("domains")} id="env-sec-domains" title="網域" help={"繼承全域時，不使用這裡的清單。\napi.anthropic.com 與 platform.claude.com 一律允許。"}>
            <SelectField name="domains_mode" label="網域與全域白名單" value={d.domains_mode} options={LIST_MODES} onChange={set("domains_mode")} />
            <ListField label="網域" name="domains" value={d.domains} error={errors.domains} onChange={set("domains")} rows={4} disabled={d.domains_mode === "inherit"} />
          </Group>
          <Group hidden={hide("packages")} id="env-sec-packages" title="套件" help="繼承全域時，不使用這裡的清單。">
            <SelectField name="packages_mode" label="套件與全域白名單" value={d.packages_mode} options={LIST_MODES} onChange={set("packages_mode")} />
            <div className="env-cols">
              <ListField label="npm" name="npm" value={d.npm} error={errors.npm} onChange={set("npm")} rows={4} disabled={d.packages_mode === "inherit"} />
              <ListField label="NuGet" name="nuget" value={d.nuget} error={errors.nuget} onChange={set("nuget")} rows={4} disabled={d.packages_mode === "inherit"} />
              <ListField label="PyPI" name="pypi" value={d.pypi} error={errors.pypi} onChange={set("pypi")} rows={4} disabled={d.packages_mode === "inherit"} />
            </div>
            <SelectField name="package_requests" label="清單外的套件請求" value={d.package_requests} options={REQUESTS} onChange={set("package_requests")} />
          </Group>
          <Group hidden={hide("container")} id="env-sec-container" title="容器">
            <div className="env-cols">
              <SelectField name="lifecycle" label="生命週期" value={d.lifecycle} options={LIFECYCLE} onChange={set("lifecycle")} />
              <Field label="閒置多久停止 (分鐘，5–1440)" error={errors.idle_minutes}>
                <input name="idle_minutes" inputMode="numeric" value={d.idle_minutes} disabled={d.lifecycle !== "idle"} onChange={(e) => set("idle_minutes")(e.target.value)} />
              </Field>
            </div>
          </Group>
          {form.conflicts.length > 0 && <StaleNote what={form.conflicts.map((k) => FIELD_LABEL[k]).join("、")} onReset={form.reset} />}
          {/* 其他區塊只在有未儲存的變更時顯示 (同 Agent 頁) */}
          {(dirty || FORM_SECTIONS.includes(section)) && (
            <div className={isNew ? "ag-actions" : dirty ? "ag-actions ag-save dirty" : "ag-actions ag-save"}>
              {dirty && !isNew && <span className="c-warn ag-dirty">有未儲存的變更</span>}
              {isNew && <InfoTip id="env-new-help" text="建立後，可以在這一頁編輯 CLAUDE.md 與 settings.json。" label="建立後的說明" />}
              <span className="sp" />
              <Btn type="submit" primary busy={save.busy} disabled={!dirty}>
                {isNew ? "建立環境" : "儲存環境設定"}
              </Btn>
            </div>
          )}
          <MessageBar error={save.error} notice={save.notice} onClose={save.error ? () => save.setError(null) : undefined} />
        </form>
        {children}
      </div>
  );
  return (
    <>
      {!isNew && (
        <CmdBar>
          {canDelete && (
            <>
              <Cmd icon="edit" label="改名" onClick={() => setRenaming(true)} disabled={del.busy} />
              <Cmd icon="x" label="刪除環境" danger busy={del.busy} disabled={agents.length > 0} onClick={() => setAsking(true)} />
              <CmdSep />
            </>
          )}
          <Cmd icon="refresh" label="重新整理" onClick={onReload} busy={reloading} />
        </CmdBar>
      )}
      <MessageBar error={del.error} onClose={del.error ? () => del.setError(null) : undefined} />
      {isNew ? (
        content
      ) : (
        <div className="side">
          <SubNav label="環境的區塊" current={section} items={ENV_SECTIONS.map((x) => ({ key: x, label: ENV_SECTION_LABEL[x], href: href({ page: "environment", name: d.name, section: x }) }))} />
          <div className="side-main">{content}</div>
        </div>
      )}
      {canDelete && (
        <RenameDialog
          open={renaming}
          kind="環境"
          name={d.name}
          path="/api/environments/rename"
          facts={ENV_RENAME_FACTS}
          onClose={() => setRenaming(false)}
          onRenamed={(to) => {
            setFlash(`已把 ${d.name} 改名為 ${to}`);
            discardUnsaved();
            go({ page: "environment", name: to }, true);
          }}
        />
      )}
      <ClashConfirm
        rows={clash ? form.conflicts.map((k) => ({ label: FIELD_LABEL[k], theirs: fieldText(k, initial[k]), mine: fieldText(k, d[k]) })) : []}
        onCancel={() => setClash(false)}
        onConfirm={() => {
          setClash(false);
          confirmWider();
        }}
      />
      <Confirm
        message={wider === null ? null : `放寬${isNew ? "新環境" : `環境 ${d.name}`} 可以連線或下載的範圍？`}
        facts={[
          ["多了", <Txt className="mono" value={(wider ?? []).join("、")} />],
        ]}
        title="確認放寬環境"
        confirmLabel={isNew ? "建立環境" : "儲存"}
        onCancel={() => setWider(null)}
        onConfirm={() => {
          setWider(null);
          void send();
        }}
      />
      <Confirm
        message={asking ? `刪除環境 ${d.name}？` : null}
        facts={[
          ["移除", "容器與它的設定"],
          ["永久轉送、Agent 的 Secret 與檔案", "一併移除"],
        ]}
        title="刪除環境"
        confirmLabel="刪除"
        typeName={d.name}
        danger
        onCancel={() => setAsking(false)}
        onConfirm={() => {
          setAsking(false);
          remove();
        }}
      />
    </>
  );
}
