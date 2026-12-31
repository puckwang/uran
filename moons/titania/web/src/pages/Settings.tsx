import { DbPairCard } from "../components/DbPair";
import { PlainNote, useDownTip } from "../components/ApplyTo";
import { copySecret, sendTo, sentText, useTargets, type Sent, type Target } from "../lib/applyTo";
import { apiOn, KeysScope, KeysThere, OwnScope, ReadOnlyScope, useWhere, useCanConfigure, useHost, useReadOnly, useHostApi, useHref, useMerged, hostOf, HostTag } from "../lib/hosts";
import { farName } from "../lib/hostScope";
import { Fragment, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { ApiError } from "../api/client";
import { AddDialog, type Errors } from "../components/AddDialog";
import { type AgentView, ECOSYSTEMS, type AuditPage, type ForwardView, type LearnView, type SessionItem, type ConfigChange, type ConfigEntry, type ConfigCheck, type ConfigSaved, type TermsView, type ConfigView, type Ecosystem, type EnvironmentView, type AccessView, type LearnReviewView, type NetworkEntry, type NetworkPaused, type NetworkRemoved, type PackageEntry, type SecretView, type VersionView } from "../api/types";
import { ForwardAt } from "../components/ForwardAt";
import { Icon } from "../components/Icon";
import { Callout } from "../components/Callout";
import { ClashConfirm, type Clash } from "../components/Conflict";
import { Orbit, Waiting } from "../components/Orbit";
import { LegalLink, TermsCallout } from "../components/Terms";
import { Select } from "../components/Select";
import { POLL, useOverview } from "../components/OverviewContext";
import { RestartBanner } from "../components/RestartBanner";
import { BadText, InfoTip, Btn, CopyButton, Cmd, CmdBar, CmdSep, Confirm, Dialog, Dot, Dropdown, Empty, Field, Filters, FormSkeleton, InlineError, LoadBar, LoadFailed, MessageBar, MinutesDialog, PageTitle, Pager, PlainBtn, SearchBox, SelectField, SortTh, StatusBar, SubNav, Switch, Tip, Txt } from "../components/ui";
import { errorText } from "../lib/coreText";
import { eachInOrder, partialError } from "../lib/batch";
import { unaffectedEnvs } from "../lib/environments";
import { loginEventText, summaryFields } from "../lib/labels";
import { formatMs, formatTime, query } from "../lib/format";
import { ecoLabel, filterCandidates, headerState, hiddenPicked, isRisky, LEARN_APPLY_MAX, LEARN_ECO_OPTIONS, learnKey, learnNotice, overApplyLimit, pickedPackages, toggleVisible, type LearnEco } from "../lib/learn";
import { canTurnOn, FEATURE_KEYS, SECRET_FEATURE, SECTION_FEATURE, sectionShown, SETUP, useFeatures, type Feature } from "../lib/features";
import { usePageDetail } from "../lib/pageTitle";
import { clean } from "../lib/text";
import { disableNotify, enableNotify, useNotifyPref, useNotifyText, type NotifyKind, type NotifyResult } from "../lib/notify";
import { formatDuration, secondsLeft } from "../lib/usage";
import { FORWARD_MAX, forwardable, forwardPeriod, stopBody } from "../lib/forwards";
import { matchText, useFilteredPage } from "../lib/paging";
import { type SettingsSection } from "../lib/router";
import { GITHUB_APP_URL, GITLAB_FINE_GRAINED, gitlabTokenUrl } from "../lib/tokens";
import { buildChanges, secretValue, changedRows, checkSecret, configClash, draftOf, draftText, FIRST_AGENT, FORMS, HELP, MAX_TEXT, NOBODY, pendingTip, permOptions, riskOf, rowKeys, SECRET_NAMES, splitList, startNeeded, toggleSubset, type Draft, type FormSection, type Row } from "../lib/settings";
import { rebase, type ServerDraft } from "../lib/serverDraft";
import { useTick } from "../lib/stamp";
import { useTight } from "../lib/viewport";
import { useSecret, useUnsavedDraft, useVolatile } from "../lib/unsaved";
import { useAction, useApi } from "../lib/useApi";
import { TerminalOnly } from "../components/TerminalOnly";
import { CERT, configGuide, confirmGuide, DB_URL, PASSWORD, secretUnset } from "../lib/terminal";
import { HostAccess } from "./HostAccess";
import { ClaudeSettings, Mirrors } from "./ClaudeSettings";
import { QueueAgents, WorkModes } from "./WorkModes";
import { PermissionRules } from "./SettingsPermissions";
import { ScanRules } from "./SettingsScan";
import { Registries } from "./SettingsUpkeep";
import { PauseBtn, PauseCmds, PauseState, usePausing, type PauseText } from "../components/Pausing";
import { useSelection } from "../lib/useSelection";
import { useSort } from "../lib/sort";
import { PackageInfo } from "../components/PackageInfo";
import { PackageName } from "../components/PackageName";
import { checkDomain, checkPackage, exactPorts, isEcosystem, splitPort } from "../lib/validate";

const SECTIONS: { id: SettingsSection; label: string; sub?: boolean }[] = [
  { id: "general", label: "一般" },
  { id: "features", label: "功能" },
  { id: "modes", label: "工作模式" },
  { id: "queue", label: "任務佇列" },
  { id: "agent", label: "Agent 共用設定" },
  { id: "gitlab", label: "GitLab" },
  { id: "gitlab-mr", label: "MR、Issue", sub: true },
  { id: "gitlab-push", label: "Push 與留言", sub: true },
  { id: "github", label: "GitHub" },
  { id: "permissions", label: "權限" },
  { id: "rules", label: "內建規則", sub: true },
  { id: "scan", label: "內容掃描", sub: true },
  { id: "db", label: "資料庫" },
  { id: "webui", label: "WebUI" },
  { id: "hosts", label: "主機連線" },
  { id: "network", label: "網路白名單" },
  { id: "packages", label: "套件白名單" },
  { id: "registries", label: "私有 registry" },
  { id: "secrets", label: "Secret" },
  { id: "claude", label: "Claude" },
  { id: "mirror", label: "維護" },
  { id: "version", label: "版本" },
];

type EcoFilter = Ecosystem | "all";
const ECO_OPTIONS: readonly { value: EcoFilter; label: string }[] = [{ value: "all", label: "全部" }, ...ECOSYSTEMS.map((e) => ({ value: e, label: e }))];

const byDomain = (r: NetworkEntry, f: { q: string }) => matchText(r.domain, f.q);
const byPackage = (p: PackageEntry, f: { q: string; eco: EcoFilter }) => (f.eco === "all" || p.ecosystem === f.eco) && matchText(p.name, f.q);
const NAME_FILTER = "篩選名稱";

function ListCommands({ onAdd, onRemove, canRemove, onRefresh, refreshing, pause, extra }: { onAdd: () => void; onRemove: () => void; canRemove: boolean; onRefresh: () => void; refreshing: boolean; pause: ReactNode; extra?: ReactNode }) {
  return (
    <CmdBar>
      <Cmd icon="add" label="新增" onClick={onAdd} />
      {pause}
      <Cmd icon="x" label="移除" onClick={onRemove} disabled={!canRemove} />
      {extra && (
        <>
          <CmdSep />
          {extra}
        </>
      )}
      <CmdSep />
      <Cmd icon="refresh" label="重新整理" onClick={onRefresh} busy={refreshing} />
    </CmdBar>
  );
}

type NetSort = "domain" | "scope";
const netValue = (r: NetworkEntry, k: NetSort) => (k === "domain" ? r.domain : r.include_subdomains ? 1 : 0);
const netPause = (r: NetworkEntry) => ({ label: r.domain, paused: r.paused === true });
type PkgSort = "eco" | "name" | "scope";
const pkgValue = (p: PackageEntry, k: PkgSort) => (k === "eco" ? p.ecosystem : k === "name" ? p.name : p.name.includes("*") ? 1 : 0);
const pkgPause = (p: PackageEntry) => ({ label: `${p.ecosystem} ${p.name}`, paused: p.paused === true, ecosystem: p.ecosystem, name: p.name });

/** 新增網域時的符合範例 (說明 icon)：含子網域時本身與子網域都符合 */
export function domainMatchText(domain: string, sub: boolean): string {
  const d = domain.trim() === "" ? "example.com" : domain.trim();
  const { host, port } = splitPort(d);
  if (port !== null) return `只符合 ${host} 的 TCP port ${port}，不含 80、443 與子網域`;
  if (exactPorts(d)) return `只符合 ${d} 的 80、443，其他 port 請寫 ${d}:8080`;
  return sub ? `符合 ${d} 本身與所有子網域 (例如 api.${d}、a.b.${d})` : `只符合 ${d}，不含子網域 (api.${d} 不符合)`;
}

/** 新增前要確認的放寬：所有子網域，或 `host:port` 與 IP */
export function allowWarning(domain: string, sub: boolean): string | null {
  if (sub) return `允許 ${domain} 的所有子網域`;
  const ports = exactPorts(domain);
  return ports === null ? null : `允許 agent 對 ${domain}${ports.length > 1 ? ` 的 ${ports.join("、")} port` : ""} 建立任何 TCP 連線。稽核只記目的地、時間與流量，看不到內容`;
}

/** 移除、暫停的項目含 `host:port` 或 IP 時 egress 重建 */
export const cutsConnections = (domains: readonly string[]): boolean => domains.some((d) => exactPorts(d) !== null);

const CUT_TEXT = "立即切斷既有連線，所有 agent 的對外連線會中斷一次";

/** 網域的檢查：以 `*.` 開頭時說明改用「含子網域」(白名單沒有萬用字元；含子網域也包含網域本身) */
export function checkAllowDomain(domain: string, sub = false): string | null {
  if (sub && splitPort(domain).port !== null) return "寫明 port 時只能是單一主機，不能含子網域";
  if (sub && exactPorts(domain) !== null) return "IP 沒有子網域";
  const m = /^\*\.(.+)$/.exec(domain);
  if (m) return `不用 *：輸入 ${m[1]} 並勾選「含子網域」(也包含 ${m[1]} 本身)`;
  return checkDomain(domain);
}

/** 移除或暫停後仍允許 `d` 的項目 (`.example.com`、`ssh.<名稱>`、`mcp.<環境>.<名稱>`) */
export function stillText(d: string, by: string): string {
  const mcp = /^mcp\.([a-z0-9-]+)\.([a-z0-9-]+)$/.exec(by);
  return mcp ? `環境 ${mcp[1]} 仍因 MCP Server ${mcp[2]} 連得到 ${d}` : `${d} 仍被 ${by} 允許`;
}

/** 移除後的訊息；`still`：仍被其他項目允許的 (那個項目也一起移除的不列) */
export function removedText(list: readonly string[], still: readonly (readonly [string, string])[]): string {
  const left = still.filter(([, by]) => !list.includes(by)).map(([d, by]) => stillText(d, by));
  return [`已移除 ${list.length} 個網域`, ...left].join("；");
}

/** Claude Code 必要的網域 (不能暫停、不能移除；同 core 的 REQUIRED_DOMAINS) */
const REQUIRED_DOMAINS = ["api.anthropic.com", "platform.claude.com"];
const NET_PAUSE: PauseText = {
  unit: "網域",
  resume: [["之後", "Agent 可以再連到"]],
  // 會切斷連線的才確認
  pause: (items) => (cutsConnections(items.map((x) => x.label)) ? { facts: [["連線", CUT_TEXT]] } : null),
};
const PAUSE_HELP = "暫停的網域留在清單上，但 Agent 不能連線。環境自己的網域不受影響。";
const PKG_PAUSE: PauseText = {
  unit: "套件",
  resume: [["之後", "Agent 可以再下載"]],
  pause: () => null,
};
const PKG_PAUSE_HELP = "暫停的套件留在清單上，但 Agent 不能下載。已經裝好的、環境自己的套件不受影響。";

function Network() {
  const api = useHostApi();
  const { data, error, loading, refreshing, reload } = useApi<NetworkEntry[]>("/api/settings/network");
  const [q, setQ] = useState("");
  const { sort, sorted, onSort } = useSort<NetworkEntry, NetSort>(data, null, netValue);
  const view = useFilteredPage(sorted, { q }, byDomain);
  const rows = view.rows;
  const keys = useMemo(() => rows.map((r) => r.domain).filter((d) => !REQUIRED_DOMAINS.includes(d)), [rows]);
  const sel = useSelection(keys);
  const action = useAction();
  const [adding, setAdding] = useState(false);
  const [domain, setDomain] = useState("");
  useVolatile(domain !== "");
  const [sub, setSub] = useState(false);
  const [errors, setErrors] = useState<Errors>({});
  /** 確認中的移除 (按下時的選取) */
  const [removing, setRemoving] = useState<string[] | null>(null);
  const pausing = usePausing({
    text: NET_PAUSE,
    act: action,
    send: async (items, paused) => {
      const { still } = await api<NetworkPaused>("/api/settings/network/pause", { method: "POST", body: { domains: items.map((x) => x.label), paused } });
      return still.map((x) => stillText(x.domain, x.covered_by));
    },
    onDone: (ok) => {
      if (ok) sel.clear();
      reload();
    },
  });

  const close = () => {
    setAdding(false);
    setDomain("");
    setSub(false);
    setErrors({});
  };

  const remove = async (list: string[]) => {
    /** 移除後仍被其他項目 (含子網域) 允許的 */
    const still: [string, string][] = [];
    const ok = await action.run(async () => {
      const r = await eachInOrder(list, async (d) => {
        const { covered_by: by } = await api<NetworkRemoved>("/api/settings/network/remove", { method: "POST", body: { domain: d } });
        if (by) still.push([d, by]);
      });
      if (r.failed) throw new ApiError(0, partialError("移除", "網域", r.done, list.length, r.failed.item, r.failed.error));
    });
    if (ok) {
      sel.clear();
      action.setNotice(removedText(list, still));
    }
    reload();
  };

  return (
    <>
      <ListCommands onAdd={() => setAdding(true)} onRemove={() => setRemoving([...sel.selected])} canRemove={sel.selected.size > 0 && !action.busy} onRefresh={reload} refreshing={refreshing} pause={<PauseCmds pausing={pausing} picked={rows.filter((r) => sel.selected.has(r.domain)).map(netPause)} />} />
      <MessageBar error={action.error ?? (data && error)} notice={action.notice} onClose={action.error ? () => action.setError(null) : undefined} />
      <Filters>
        <SearchBox value={q} onChange={setQ} placeholder={NAME_FILTER} />
      </Filters>
      <LoadBar on={refreshing} />
      <div className="tablewrap">
        <table className="grid">
          <thead>
            <tr>
              <th className="cb">
                <input type="checkbox" aria-label="全選" checked={sel.all} onChange={sel.toggleAll} />
              </th>
              <SortTh k="domain" label="網域" sort={sort} onSort={onSort} />
              <SortTh k="scope" label="範圍" className="t-opt-s" sort={sort} onSort={onSort} />
              <th>
                狀態 <InfoTip id="net-pause-help" text={PAUSE_HELP} label="暫停的說明" />
              </th>
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 && <Empty cols={4} loading={loading} error={data === null ? error : null} onRetry={reload} />}
            {rows.map((r) => {
              const ports = exactPorts(r.domain);
              const scope = ports !== null ? `TCP ${ports.join("、")}` : r.include_subdomains ? "含子網域" : "精確";
              return (
              <tr key={r.domain} className={sel.selected.has(r.domain) ? "picked" : undefined}>
                <td className="cb">
                  <input type="checkbox" aria-label={`選取 ${r.domain}`} title={REQUIRED_DOMAINS.includes(r.domain) ? "Claude Code 必要的網域，不能暫停或移除" : undefined} disabled={REQUIRED_DOMAINS.includes(r.domain)} checked={sel.selected.has(r.domain)} onChange={() => sel.toggle(r.domain)} />
                </td>
                <td className="mono t-main">
                  <Txt value={r.domain} />
                  <span className="t-more-s t-sub">{scope}</span>
                </td>
                <td className="t-opt-s">{scope}</td>
                <td className="net-state">
                  <PauseState paused={r.paused === true} />
                  {!REQUIRED_DOMAINS.includes(r.domain) && <PauseBtn pausing={pausing} item={netPause(r)} />}
                </td>
              </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      <Pager page={view.page} pages={view.pages} total={view.total} onPage={view.setPage} selected={sel.selected.size} />
      {pausing.dialog}
      <Confirm
        message={removing === null ? null : `移除 ${removing.length} 個網域？`}
        title="移除網域"
        confirmLabel="移除"
        danger
        facts={[
          ["網域", <Txt className="mono" value={(removing ?? []).join("、")} />],
          ["之後", "agent 不能再連到 (環境自己的網域不受影響)"],
          ...(cutsConnections(removing ?? []) ? [["連線", CUT_TEXT] as [string, string]] : []),
        ]}
        onCancel={() => setRemoving(null)}
        onConfirm={() => {
          const list = removing;
          setRemoving(null);
          if (list) void remove(list);
        }}
      />
      <AddDialog
        open={adding}
        title="新增網域"
        onClose={close}
        errors={errors}
        setErrors={setErrors}
        validate={() => ({ domain: checkAllowDomain(domain, sub) })}
        wide={() => allowWarning(domain, sub)}
        send={async () => {
          await api("/api/settings/network", { method: "POST", body: { domain, include_subdomains: sub } });
          action.setNotice(`已新增 ${domain}`);
          reload();
        }}
      >
        <Field label="網域" error={errors.domain ?? (domain.startsWith("*.") ? checkAllowDomain(domain) : null)}>
          <input name="domain" className="mono" value={domain} maxLength={255} onChange={(e) => setDomain(e.target.value)} placeholder="example.com 或 192.168.1.10:8080" spellCheck={false} autoCapitalize="none" autoFocus />
        </Field>
        <span className="check-row">
          <label className="check">
            <input type="checkbox" checked={sub} onChange={(e) => setSub(e.target.checked)} />
            含子網域
          </label>
          <InfoTip id="net-sub-help" text={domainMatchText(domain, sub)} label="符合的網域" />
        </span>
      </AddDialog>
    </>
  );
}

function Packages() {
  const api = useHostApi();
  const { data, error, loading, refreshing, reload } = useApi<PackageEntry[]>("/api/settings/packages");
  const [q, setQ] = useState("");
  const [ecoFilter, setEcoFilter] = useState<EcoFilter>("all");
  const { sort, sorted, onSort } = useSort<PackageEntry, PkgSort>(data, null, pkgValue);
  const view = useFilteredPage(sorted, { q, eco: ecoFilter }, byPackage);
  const rows = view.rows;
  const keyOf = (p: PackageEntry) => `${p.ecosystem}\u0000${p.name}`;
  const keys = useMemo(() => rows.map(keyOf), [rows]);
  const sel = useSelection(keys);
  const action = useAction();
  const learn = useLearn(reload);
  const [adding, setAdding] = useState(false);
  const [eco, setEco] = useState<Ecosystem>("npm");
  const [name, setName] = useState("");
  useVolatile(name !== "");
  const [errors, setErrors] = useState<Errors>({});

  const close = () => {
    setAdding(false);
    setName("");
    setErrors({});
  };

  const pausing = usePausing({
    text: PKG_PAUSE,
    act: action,
    send: async (items: readonly ReturnType<typeof pkgPause>[], paused) => {
      await api("/api/settings/packages/pause", { method: "POST", body: { packages: items.map((p) => ({ ecosystem: p.ecosystem, name: p.name })), paused } });
      return [];
    },
    onDone: (ok) => {
      if (ok) sel.clear();
      reload();
    },
  });
  /** 確認中的移除 (按下時的選取) */
  const [removing, setRemoving] = useState<PackageEntry[] | null>(null);
  const remove = async (picked: PackageEntry[]) => {
    // 一次送出 (portia 只重建一次)；有一筆已不在清單時整批不移除
    const ok = await action.run(
      () => api("/api/settings/packages/remove", { method: "POST", body: { packages: picked.map((p) => ({ ecosystem: p.ecosystem, name: p.name })) } }),
      `已移除 ${picked.length} 個套件`,
    );
    if (ok) sel.clear();
    reload();
  };

  return (
    <>
      <ListCommands onAdd={() => setAdding(true)} onRemove={() => setRemoving(rows.filter((p) => sel.selected.has(keyOf(p))))} canRemove={sel.selected.size > 0 && !action.busy} onRefresh={() => (reload(), learn.refresh())} refreshing={refreshing} pause={<PauseCmds pausing={pausing} picked={rows.filter((p) => sel.selected.has(keyOf(p))).map(pkgPause)} />} extra={<LearnCommands learn={learn} />} />
      <MessageBar error={action.error ?? (data && error)} notice={action.notice ?? learn.act.notice} onClose={action.error ? () => action.setError(null) : undefined} />
      <LearnPanel learn={learn} />
      <Filters>
        <SearchBox value={q} onChange={setQ} placeholder={NAME_FILTER} />
        <Dropdown label="生態系" value={ecoFilter} options={ECO_OPTIONS} onChange={setEcoFilter} />
      </Filters>
      <LoadBar on={refreshing} />
      <div className="tablewrap">
        <table className="grid">
          <thead>
            <tr>
              <th className="cb">
                <input type="checkbox" aria-label="全選" checked={sel.all} onChange={sel.toggleAll} />
              </th>
              <SortTh k="eco" label="生態系" className="col-eco" sort={sort} onSort={onSort} />
              <SortTh k="name" label="名稱" sort={sort} onSort={onSort} />
              <SortTh k="scope" label="範圍" className="t-opt-s" sort={sort} onSort={onSort} />
              <th>
                狀態 <InfoTip id="pkg-pause-help" text={PKG_PAUSE_HELP} label="暫停的說明" />
              </th>
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 && <Empty cols={5} loading={loading} error={data === null ? error : null} onRetry={reload} />}
            {rows.map((p) => {
              const k = keyOf(p);
              return (
                <tr key={k} className={sel.selected.has(k) ? "picked" : undefined}>
                  <td className="cb">
                    <input type="checkbox" aria-label={`選取 ${p.name}`} checked={sel.selected.has(k)} onChange={() => sel.toggle(k)} />
                  </td>
                  <td>
                    <Txt value={p.ecosystem} />
                  </td>
                  <td className="mono">
                    <PackageName eco={p.ecosystem} name={p.name} />
                  </td>
                  <td className="t-opt-s">{p.name.includes("*") ? <span className="tag warn">萬用字元</span> : "精確"}</td>
                  <td className="net-state">
                    <PauseState paused={p.paused === true} />
                    <PauseBtn pausing={pausing} item={pkgPause(p)} />
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      <Pager page={view.page} pages={view.pages} total={view.total} onPage={view.setPage} selected={sel.selected.size} />
      {pausing.dialog}
      <Confirm
        message={removing === null ? null : `移除 ${removing.length} 個套件？`}
        title="移除套件"
        confirmLabel="移除"
        danger
        facts={[
          ["套件", <Txt className="mono" value={(removing ?? []).map((p) => `${p.ecosystem} ${p.name}`).join("、")} />],
          ["之後", "agent 不能再安裝 (環境自己的套件不受影響)"],
        ]}
        onCancel={() => setRemoving(null)}
        onConfirm={() => {
          const list = removing;
          setRemoving(null);
          if (list) void remove(list);
        }}
      />
      <AddDialog
        open={adding}
        title="新增套件"
        onClose={close}
        errors={errors}
        setErrors={setErrors}
        validate={() => ({ ecosystem: isEcosystem(eco) ? null : "生態系需為 npm、nuget 或 pypi", name: checkPackage(eco, name) })}
        wide={() => (name.includes("*") ? `允許 ${eco} 中所有符合 ${name} 的套件` : null)}
        send={async () => {
          await api("/api/settings/packages", { method: "POST", body: { ecosystem: eco, name } });
          action.setNotice(`已新增 ${name}`);
          reload();
        }}
      >
        <SelectField name="ecosystem" label="生態系" value={eco} options={ECOSYSTEMS.map((x) => ({ value: x, label: x }))} onChange={setEco} error={errors.ecosystem} />
        <Field label="名稱" error={errors.name}>
          <input name="name" className="mono" value={name} maxLength={214} onChange={(e) => setName(e.target.value)} spellCheck={false} autoCapitalize="none" autoFocus />
        </Field>
      </AddDialog>
    </>
  );
}

/** 名稱旁的說明：滑鼠移上或鍵盤聚焦時顯示 */
/** 一列「名稱 | 控制項」；控制項與「待確認」在同一格垂直置中 */
const NOTIFY_ERROR: Record<Exclude<NotifyResult, "on">, string> = {
  refused: "瀏覽器沒有允許通知：在瀏覽器的網站設定允許這個網站的通知，再開啟",
  unsupported: "這個瀏覽器不能由網頁發通知 (例如 Android 的 Chrome)",
};

/** 待核准的瀏覽器通知 (存在這個瀏覽器，不寫進 uran 設定)；瀏覽器不支援時不顯示 */
function BrowserNotify() {
  const [agent] = useNotifyPref("agent");
  const [text, setText] = useNotifyText();
  if (typeof Notification === "undefined") return null;
  return (
    <section className="fcard" aria-label="這個瀏覽器">
      <h3>這個瀏覽器</h3>
      <NotifySwitch kind="approvals" label="核准通知" help="有新的待核准，或 Agent 改完設定時，由這個瀏覽器通知。" />
      <NotifySwitch kind="agent" label="Agent 通知" help={"Agent 做完長工作、卡住或你要求時，由這個瀏覽器通知。\n這個網頁要開著且沒有登出，在背景也可以。"} />
      {agent === "on" && Notification.permission === "granted" && (
        <FormRow label="通知顯示內容" labelId="set-notify-text" help={"通知寫出對話標題與 Agent 的文字，鎖定畫面或分享螢幕時別人看得到。關閉時只寫哪個 Agent。\n處理過不受信任內容的對話一律不顯示。"}>
          <Switch checked={text === "on"} label="通知顯示內容" onChange={(v) => setText(v ? "on" : "off")} />
        </FormRow>
      )}
    </section>
  );
}

function NotifySwitch({ kind, label, help }: { kind: NotifyKind; label: string; help: string }) {
  const [pref] = useNotifyPref(kind);
  // 瀏覽器封鎖了這個網站的通知，或你沒有允許：開不起來時說明怎麼辦
  const [result, setResult] = useState<NotifyResult>("on");
  const on = pref === "on" && Notification.permission === "granted";
  const change = async (v: boolean) => {
    if (!v) disableNotify(kind);
    setResult(v ? await enableNotify(kind) : "on");
  };
  return (
    <FormRow label={label} labelId={`set-notify-${kind}`} help={help} error={on || result === "on" ? null : NOTIFY_ERROR[result]}>
      <Switch checked={on} label={label} onChange={(v) => void change(v)} />
    </FormRow>
  );
}

function FormRow({ label, labelId, children, error, help }: { label: string; labelId: string; children: ReactNode; error?: string | null; help?: string }) {
  return (
    <div className="frow">
      <span className="frow-k">
        <span id={labelId}>{label}</span>
        {help && <InfoTip id={`${labelId}-help`} text={help} />}
      </span>
      <div className="frow-c">
        {children}
        {error && (
          <span className="frow-e" role="alert">
            <Txt value={error} />
          </span>
        )}
      </div>
    </div>
  );
}

/** 底部固定列：有修改才可按；送出中轉圈。`count`：修改的項目數 */
function SaveBar({ dirty, count, busy, onSave, onReset }: { dirty: boolean; count: number; busy: boolean; onSave: () => void; onReset: () => void }) {
  return (
    <div className={dirty ? "savebar dirty" : "savebar"}>
      <span className="savebar-n c-warn" aria-live="polite">
        {dirty ? `${count} 項變更` : ""}
      </span>
      <Btn primary busy={busy} disabled={!dirty} onClick={onSave}>
        儲存
      </Btn>
      <Btn disabled={!dirty || busy} onClick={onReset}>
        復原
      </Btn>
    </div>
  );
}

const isForm = (s: SettingsSection): s is FormSection => Object.prototype.hasOwnProperty.call(FORMS, s);

const rowId = (key: string) => `set-${key.replace(/[^a-z0-9]/g, "-")}`;
/** 設定分組的 id (區段導覽) */
/** 區段的 id：以順序編號 (同一分頁可能有同名的群組) */
const groupId = (section: string, i: number) => `set-g-${section}-${i}`;

/** 各台設定好的 Agent；目前的值不在其中時 (Agent 刪除、主機連不上) 照樣列出 */
function AgentControl({ label, value, disabled, onChange }: { label: string; value: string; disabled: boolean; onChange: (v: string) => void }) {
  const host = useHost();
  const agents = useMerged<AgentView>("/api/agents", POLL).data ?? [];
  // 以設定所屬的那台來看：它自己的 Agent 前面不加主機
  const ref = (a: { host?: string; name: string }) => {
    const at = hostOf(host, a);
    return at === host || at === null ? a.name : farName(at, a.name);
  };
  const refs = agents.filter((a) => a.configured).map(ref);
  const options = ["", ...refs, ...(value === "" || refs.includes(value) ? [] : [value])].map((v) => ({ value: v, label: v === "" ? FIRST_AGENT : v }));
  return <Select label={label} value={value} options={options} disabled={disabled} onChange={onChange} />;
}

function Control({ row, entry, value, onChange }: { row: Row; entry: ConfigEntry | undefined; value: string | boolean; onChange: (v: string | boolean) => void }) {
  const disabled = entry?.writable !== true;
  const labelId = rowId(row.key);
  const k = row.kind;
  if (k.t === "perm") {
    return <Select label={row.label} value={String(value)} options={permOptions(k)} disabled={disabled} onChange={onChange} />;
  }
  if (k.t === "bool") return <Switch label={row.label} checked={value === true} disabled={disabled} onChange={onChange} />;
  if (k.t === "agent") return <AgentControl label={row.label} value={String(value)} disabled={disabled} onChange={onChange} />;
  if (k.t === "choice") {
    // 伺服器的值不在選項中時照原樣顯示 (停用)
    const opts = k.options.some((o) => o.value === value) ? k.options : [...k.options, { value: String(value), label: draftText(k, value) }];
    return <Select label={row.label} value={String(value)} options={opts} disabled={disabled} onChange={onChange} />;
  }
  if (k.t === "subset") {
    const on = new Set(splitList(String(value)));
    const warns = k.options.filter((o) => o.warn && on.has(o.value));
    return (
      <div className="subset" role="group" aria-labelledby={labelId}>
        {k.options.map((o) => (
          <label key={o.value} className="check">
            <input type="checkbox" name={`${row.key}.${o.value}`} checked={on.has(o.value)} disabled={disabled} onChange={(e) => onChange(toggleSubset(k, String(value), o.value, e.target.checked))} />
            {o.label}
          </label>
        ))}
        {warns.map((o) => (
          <span key={o.value} className="tag warn" role="note">
            <Txt value={o.warn!} />
          </span>
        ))}
      </div>
    );
  }
  // 唯讀的文字、數字、清單：純文字 (不用停用的輸入框)；說明在名稱旁的 ⓘ
  if (disabled && entry !== undefined && (k.t === "text" || k.t === "int" || k.t === "list")) {
    const text = k.t === "list" ? draftText(k, value) : String(value);
    return <span className={k.t === "int" ? "frow-t" : "frow-t mono"}>{text === "" ? "—" : text}</span>;
  }
  if (k.t === "list") {
    // 清單：多行輸入框 (一行一項，也接受逗號或空白分隔)；行數隨項目增加
    const lines = String(value).split("\n").length;
    const nobody = value === NOBODY;
    return (
      <>
      <textarea
        className="inp area mono"
        aria-labelledby={labelId}
        name={row.key}
        value={nobody ? "" : String(value)}
        disabled={disabled || nobody}
        rows={Math.min(10, Math.max(3, lines + 1))}
        placeholder={nobody ? "沒有人" : k.inherit && value === "" ? (row.key.endsWith(".trigger_users") ? "同 GitLab 的觸發者" : "同 GitLab 信任的使用者") : "一行一項"}
        spellCheck={false}
        autoCapitalize="none"
        autoComplete="off"
        onChange={(e) => onChange(e.target.value)}
      />
      {k.inherit && (
        <label className="check">
          <input type="checkbox" name={`${row.key}.nobody`} checked={nobody} disabled={disabled} onChange={(e) => onChange(e.target.checked ? NOBODY : "")} />
          沒有人
        </label>
      )}
      </>
    );
  }
  return (
    <input
      className={k.t === "text" && k.mono ? "inp mono" : "inp"}
      aria-labelledby={labelId}
      name={row.key}
      value={String(value)}
      disabled={disabled}
      maxLength={k.t === "int" ? 10 : MAX_TEXT}
      inputMode={k.t === "int" ? "numeric" : undefined}
      spellCheck={false}
      autoCapitalize="none"
      autoComplete="off"
      onChange={(e) => onChange(e.target.value)}
    />
  );
}

const LEARN_MAX = 60;

/** 學習模式的狀態與操作 (操作在工具列，狀態與審查在工具列下方) */
function useLearn(onApplied: () => void) {
  const api = useHostApi();
  const { data, reload } = useApi<LearnView>("/api/learn", POLL);
  const overview = useOverview();
  const act = useAction();
  const [asking, setAsking] = useState(false);
  const [discarding, setDiscarding] = useState(false);
  const [review, setReview] = useState<LearnReviewView | null>(null);
  const refresh = () => {
    reload();
    overview.reload();
  };
  /** 結束審查 (加入勾選的；空陣列為全部捨棄) */
  const apply = (packages: { ecosystem: Ecosystem; name: string }[]) =>
    void act
      .run(() => api("/api/learn/apply", { method: "POST", body: { packages } }), packages.length > 0 ? `已加入 ${packages.length} 個套件到白名單` : "已捨棄這次學到的套件")
      .then((ok) => {
        refresh();
        if (ok) {
          setReview(null);
          onApplied();
        }
      });
  const stop = () => void act.run(() => api("/api/learn/stop", { method: "POST" }), "學習模式已結束").then(refresh);
  const view = () => void act.run(async () => setReview(await api<LearnReviewView>("/api/learn/review")));
  return { data, act, asking, setAsking, discarding, setDiscarding, review, setReview, refresh, apply, stop, view };
}

type Learn = ReturnType<typeof useLearn>;

/** 工具列上的學習模式操作：關閉時「開始學習」、進行中「結束學習」、待勾選「檢視學到的套件」 */
function LearnCommands({ learn }: { learn: Learn }) {
  const s = learn.data?.state;
  if (s === "off") return <Cmd icon="play" label="開始學習" onClick={() => learn.setAsking(true)} />;
  if (s === "active") return <Cmd icon="stop" label="結束學習" onClick={learn.stop} busy={learn.act.busy} />;
  if (s === "review" && learn.review === null) return <Cmd icon="list" label="檢視學到的套件" onClick={learn.view} busy={learn.act.busy} />;
  return null;
}

/** 學習模式的剩餘時間 (每秒更新，不逐次讀給螢幕閱讀器) */
function LearnLeft({ until }: { until: number | null }) {
  const now = useTick(1000);
  return (
    <span className="stbar-i" aria-live="off">
      剩餘 {formatDuration(secondsLeft(until, now))}
    </span>
  );
}

/** 學習模式的狀態 (關閉時不顯示)、審查表格與對話框 */
function LearnPanel({ learn }: { learn: Learn }) {
  const api = useHostApi();
  const { data, review } = learn;
  if (!data) return null;
  const tone = data.state === "active" ? "warn" : data.state === "review" ? "run" : "off";
  const text = data.state === "active" ? "進行中" : data.state === "review" ? "已結束，待勾選" : "關閉";
  return (
    <div className="pk-learn" role="region" aria-label="學習模式">
      {data.state !== "off" && (
        <StatusBar label="學習模式" error={learn.act.error}>
          <Dot tone={tone}>學習模式 {text}</Dot>
          {data.state === "active" && <LearnLeft until={data.until_ms} />}
        </StatusBar>
      )}
      {data.state === "off" && <MessageBar error={learn.act.error} />}
      {review !== null && <LearnReview review={review} busy={learn.act.busy} onApply={learn.apply} onDiscard={() => learn.setDiscarding(true)} onCancel={() => learn.setReview(null)} />}
      <Confirm
        message={learn.discarding ? "捨棄這次學到的所有套件？" : null}
        facts={[
          ["之後", "結束學習模式"],
          ["復原", "捨棄後無法復原"],
        ]}
        title="全部捨棄"
        confirmLabel="全部捨棄"
        danger
        onCancel={() => learn.setDiscarding(false)}
        onConfirm={() => {
          learn.setDiscarding(false);
          learn.apply([]);
        }}
      />
      {learn.asking && (
        <MinutesDialog
          open={learn.asking}
          title="開始學習模式"
          max={LEARN_MAX}
          initial={10}
          confirmLabel="確認開始"
          risk={{
            headline: "期間內 agent 可以下載任何套件。",
            facts: [
              ["範圍", "npm、NuGet、PyPI"],
              ["記錄", "只記錄、不阻擋"],
              ["結束後", "勾選要加入白名單的套件"],
            ],
          }}
          onClose={() => learn.setAsking(false)}
          onSubmit={async (minutes) => {
            try {
              await api("/api/learn/start", { method: "POST", body: { minutes } });
            } finally {
              learn.refresh();
            }
          }}
        />
      )}
    </div>
  );
}

/** 截斷的清單：完整內容放在 title (清洗後) */
function ListCell({ items, className }: { items: readonly string[]; className: string }) {
  const text = clean(items.join(", "));
  return (
    <td className={className} title={text}>
      {items.length === 0 ? "—" : text}
    </td>
  );
}

/**
 * 學到的套件：篩選 (生態系、名稱)、表格勾選、加入白名單或全部捨棄。
 * 全選只勾畫面上的列，且略過疑似 typosquat 的列 (需逐一勾選)；篩選隱藏的勾選保留，送出時一併加入。
 */
function LearnReview({ review, busy, onApply, onDiscard, onCancel }: { review: LearnReviewView; busy: boolean; onApply: (p: { ecosystem: Ecosystem; name: string }[]) => void; onDiscard: () => void; onCancel: () => void }) {
  const list = review.items;
  const envs = useApi<EnvironmentView[]>("/api/environments");
  const notice = learnNotice(review);
  const [eco, setEco] = useState<LearnEco>("all");
  const [q, setQ] = useState("");
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  /** 展開資料的套件 */
  const [shown, setShown] = useState<string | null>(null);
  useVolatile(selected.size > 0);
  const visible = useMemo(() => filterCandidates(list, { eco, q }), [list, eco, q]);
  const head = headerState(visible, selected);
  const picked = pickedPackages(list, selected);
  const hidden = hiddenPicked(list, visible, selected);
  const risky = list.some(isRisky);
  const over = overApplyLimit(picked.length);
  const toggle = (k: string) =>
    setSelected((p) => {
      const n = new Set(p);
      if (n.has(k)) n.delete(k);
      else n.add(k);
      return n;
    });
  return (
    <div className="pk-review" role="group" aria-label="學到的套件">
      {notice !== null && (
        <p className="msgbar" role="status">
          <Txt value={notice} />
        </p>
      )}
      <div className="pk-review-bar">
        <SearchBox value={q} onChange={setQ} placeholder={NAME_FILTER} label="篩選套件名稱" />
        <Dropdown label="生態系" value={eco} options={LEARN_ECO_OPTIONS} onChange={setEco} />
        <span className="pk-review-sp" />
        <span className={over ? "pk-review-count c-bad" : "pk-review-count"} aria-live="polite">
          已選 {picked.length} / 共 {list.length} (上限 {LEARN_APPLY_MAX})
          {hidden > 0 && ` (${hidden} 個不在篩選結果中)`}
        </span>
        {over && <Tip tone="bad" text={`一次最多加入 ${LEARN_APPLY_MAX} 個，沒勾的會捨棄，不能分批。請減少勾選，或在終端機以 uran package learn review 加入`} />}
      </div>
      <div className="pk-review-tw">
        <table className="grid pk-review-t">
          <thead>
            <tr>
              <th className="cb">
                <input
                  type="checkbox"
                  aria-label="全選"
                  ref={(el) => {
                    if (el) el.indeterminate = head.indeterminate;
                  }}
                  checked={head.checked}
                  disabled={head.disabled}
                  onChange={() => setSelected((p) => toggleVisible(visible, p))}
                />
              </th>
              <th className="pk-col-eco">生態系</th>
              <th>套件</th>
              <th>版本</th>
              <th className="num">次數</th>
              <th>第一次 / 最後一次</th>
              <th>來源</th>
              <th>風險</th>
            </tr>
          </thead>
          <tbody>
            {visible.length === 0 && (
              <tr>
                <td colSpan={8} className="dim pk-review-empty">
                  {list.length === 0 ? "沒有新的套件" : "沒有符合篩選的套件"}
                </td>
              </tr>
            )}
            {visible.map((c) => {
              const k = learnKey(c);
              const on = selected.has(k);
              const unaffected = unaffectedEnvs(c, envs.data ?? []);
              return (
                <Fragment key={k}>
                <tr className={on ? "picked" : undefined}>
                  <td className="cb">
                    <input type="checkbox" aria-label={`選取 ${clean(c.name)}`} checked={on} onChange={() => toggle(k)} />
                  </td>
                  <td>
                    <Txt value={ecoLabel(c.ecosystem)} />
                  </td>
                  <td className="mono pk-col-name" title={clean(c.name)}>
                    <PackageName eco={c.ecosystem} name={c.name} />{" "}
                    <button type="button" className="linkbtn" aria-expanded={shown === k} aria-label={`${shown === k ? "收合" : "查看"} ${clean(c.name)} 的資料`} onClick={() => setShown(shown === k ? null : k)}>
                      {shown === k ? "收合" : "資料"}
                    </button>
                  </td>
                  <ListCell items={c.versions} className="mono pk-col-ver" />
                  <td className="num">
                    <Txt value={c.count} />
                  </td>
                  <td className="pk-col-time">
                    {formatMs(c.first_ms)} / {formatMs(c.last_ms)}
                  </td>
                  <ListCell items={c.clients} className="pk-col-src" />
                  <td>
                    {isRisky(c) && (
                      <span className="chip warn pk-risk">
                        疑似 typosquat：像 <PackageName className="mono" eco={c.ecosystem} name={c.similar_to ?? ""} />
                      </span>
                    )}
                    {unaffected.length > 0 && (
                      <span className="chip warn pk-risk" title="這些環境只用自己的套件清單：加入全域白名單後仍會被擋，要到環境頁加入">
                        仍會擋：<Txt value={unaffected.join("、")} />
                      </span>
                    )}
                  </td>
                </tr>
                {shown === k && (
                  <tr>
                    <td />
                    <td colSpan={7}>
                      <PackageInfo eco={c.ecosystem} name={c.name} />
                    </td>
                  </tr>
                )}
                </Fragment>
              );
            })}
          </tbody>
        </table>
      </div>
      <div className="pk-learn-f">
        <Btn primary busy={busy} disabled={picked.length === 0 || over} onClick={() => onApply(picked)}>
          加入白名單 ({picked.length})
        </Btn>
        <InfoTip id="pk-learn-help" text={`沒勾的套件會捨棄。${risky ? "\n名稱很像常見套件、疑似仿冒的，「全選」不會勾；確認名稱後再逐一勾選。" : ""}`} />
        <Btn disabled={busy} onClick={onDiscard}>
          全部捨棄
        </Btn>
        <Btn onClick={onCancel}>取消</Btn>
      </div>
    </div>
  );
}

/** WebUI：登入中的 session (登出其他) 與最近的登入紀錄 */
function SessionCards() {
  const api = useHostApi();
  const { data, error, reload } = useApi<SessionItem[]>("/api/sessions");
  const logins = useApi<AuditPage>(`/api/audit/host${query({ days: 30, q: "", category: "logins", origin: "all", event: "", page: 1, size: 20 })}`);
  const act = useAction();
  const others = (data ?? []).filter((s) => !s.current).length;
  return (
    <>
      <MessageBar error={null} notice={act.notice} />
      <section className="fcard" aria-label="Session">
        <h3>Session</h3>
        {data === null && (error !== null ? <InlineError error={error} onRetry={reload} /> : <Waiting text="讀取 session 中" small />)}
        {(data ?? []).map((s, i) => (
          <div key={i} className="frow">
            <span className="frow-k">{s.current ? "這個瀏覽器" : "其他"}</span>
            <div className="frow-c">
              <span className="frow-t">
                登入 {formatTime(new Date(s.created_ms).toISOString(), false)} · 最後操作 {formatTime(new Date(s.last_ms).toISOString(), false)}
              </span>
            </div>
          </div>
        ))}
        <div className="frow">
          <span className="frow-k" />
          <div className="frow-c">
            <Btn busy={act.busy} disabled={others === 0} onClick={() => void act.run(() => api("/api/sessions/revoke-others", { method: "POST" }), `已登出其他 ${others} 個 session`).then(reload)}>
              登出其他 session
            </Btn>
            {act.error && (
              <span className="frow-e" role="alert">
                <Txt value={act.error} />
              </span>
            )}
          </div>
        </div>
      </section>
      <section className="fcard" aria-label="登入紀錄">
        <h3>登入紀錄</h3>
        {logins.data === null && logins.error ? (
          <InlineError error={logins.error} onRetry={logins.reload} />
        ) : (
        <div className="tablewrap">
          <table className="grid set-logins t-cards">
            <thead>
              <tr>
                <th>時間</th>
                <th>事件</th>
                <th>帳號</th>
              </tr>
            </thead>
            <tbody>
              {(logins.data?.entries ?? []).length === 0 && <Empty cols={3} loading={logins.initial} />}
              {logins.data?.entries.map((e, i) => {
                const f = summaryFields(e.summary);
                const failed = e.event.startsWith("web_login_failed");
                const text = loginEventText(e.event, f);
                return (
                  <tr key={i}>
                    <td className="dim set-col-time">{formatTime(e.ts)}</td>
                    <td className="t-full">
                      {failed ? (
                        <span className="c-bad">
                          <BadText>{text}</BadText>
                        </span>
                      ) : (
                        text
                      )}
                    </td>
                    <td className="mono">
                      <Txt value={(failed ? f.get("user") : f.get("actor")) ?? "—"} />
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
        )}
      </section>
    </>
  );
}

/** WebUI 的密碼：只顯示設定時間 */
function WebPassword() {
  const { data } = useApi<SecretView[]>("/api/settings/secrets");
  const st = data?.find((s) => s.name === "web-password");
  return (
    <FormRow label="密碼" labelId="set-web-password">
      <span className="frow-t">{st?.set ? `最後變更 ${formatTime(st.updated, false)}` : "—"}</span>
      <TerminalOnly guide={PASSWORD} />
    </FormRow>
  );
}

/** WebUI 的憑證：來源與自備的到期日 */
function WebCert() {
  const { data } = useApi<AccessView>("/api/settings/access");
  const until = data?.web_cert_until_ms ?? null;
  return (
    <FormRow label="憑證" labelId="set-web-cert">
      <span className="frow-t">{data === null ? "—" : !data.web_cert_custom ? "uran 自己簽發" : until === null ? "自備" : `自備，${dateOf(new Date(until).toISOString())} 到期`}</span>
      <TerminalOnly guide={CERT} />
    </FormRow>
  );
}

/** 一般、Agent、GitLab、Auto、資料庫、WebUI：分組卡片的表單 */
/** 列的設定值 (三態權限：兩個鍵都可寫才可寫，任一個待確認就是待確認) */
function entryOf(r: Row, entries: ReadonlyMap<string, ConfigEntry>): ConfigEntry | undefined {
  if (r.kind.t !== "perm") return entries.get(r.key);
  const parts = rowKeys(r).map((k) => entries.get(k));
  if (parts.some((p) => p === undefined)) return undefined;
  return { key: r.key, value: null, writable: parts.every((p) => p!.writable), pending: parts.some((p) => p!.pending), proposed: parts.find((p) => p!.pending)?.proposed ?? null };
}

/** GitLab 的設定 (GitLab 的三個項目與任務佇列)：儲存前檢查會不會停止處理 GitLab 任務、觸發者旁顯示條款風險 */
const GITLAB_FORMS: readonly FormSection[] = ["gitlab", "gitlab-mr", "gitlab-push", "queue"];

/** GitLab、GitHub 的列名 (startNeeded 加的前綴)：收緊由執行中的 daemon 立即採用，其他在 uran start 後生效 */
const gitlabKey = (item: string) => item.startsWith("GitLab ") || item.startsWith("GitHub ");

/** 功能關著時，它的設定頁頂部：到哪裡開啟 */
function FeatureOff({ setup }: { setup: boolean }) {
  const href = useHref();
  return (
    <section className="fcard" aria-label="狀態">
      <FormRow label="狀態" labelId="set-feature-off">
        <span className="frow-t">
          沒有開啟，{setup ? "連線填好後" : ""}到 <a href={href({ page: "settings", section: "features" })}>設定 → 功能</a> 開啟
        </span>
      </FormRow>
    </section>
  );
}

/** 「功能」頁的列：要先填好連線才能開的，連到填的地方；開著的一律可以關 */
function setupOf(key: string, entries: ReadonlyMap<string, ConfigEntry>): { section: SettingsSection; ready: boolean } | null {
  const f = (Object.keys(SETUP) as Feature[]).find((x) => FEATURE_KEYS[x] === key);
  if (f === undefined || !entries.has(key)) return null;
  return { section: SETUP[f]!.section, ready: canTurnOn(f, (k) => entries.get(k)?.value) };
}

function ConfigForm({ section, head, onSaved }: { section: FormSection; head?: ReactNode; onSaved: () => void }) {
  const href = useHref();
  const api = useHostApi();
  const features = useFeatures();
  const off = SECTION_FEATURE[section];
  const groups = useMemo(() => FORMS[section].filter((g) => g.feature === undefined || features.on(g.feature)), [section, features]);
  const webui = section === "webui";
  const { data, error, loading, reload } = useApi<ConfigView>("/api/settings/config");
  const entries = useMemo(() => new Map((data?.entries ?? []).map((e) => [e.key, e])), [data]);
  const base = useMemo(() => draftOf(groups, data?.entries ?? []), [groups, data]);
  // base：各欄位的起點 (上次採用的伺服器值)；儲存後為送出的草稿 (送出的值一律以伺服器的為準，例如放寬的留在待確認)
  const [form, setForm] = useState<ServerDraft<Draft>>({ base, draft: base });
  const draft = form.draft;
  const [errors, setErrors] = useState<Record<string, string>>({});
  const save = useAction();
  const cancel = useAction();
  // 條款風險 (GitLab 分頁)：觸發者下方的警告；儲存前的檢查 (B)
  const terms = useApi<TermsView>(section === "queue" ? "/api/terms" : null, POLL);
  const [clash, setClash] = useState<Clash[]>([]);
  const [stopWarn, setStopWarn] = useState<{ message: string; run: () => void } | null>(null);
  // 重新讀取時沒改過的鍵採用伺服器的值，改過的保留：在同一次 render 換掉草稿 (不留一個畫面的空白值可以輸入)。
  const [lastBase, setLastBase] = useState(base);
  if (base !== lastBase) {
    setLastBase(base);
    setForm(rebase(form, base));
    setErrors({});
  }

  const writable = (key: string) => entries.get(key)?.writable === true;
  const changed = changedRows(groups, writable, base, draft);
  const dirty = changed.length > 0;
  const stored = useUnsavedDraft(changed.length, draft);
  // 輸入中就檢查 (修改過的欄位)：格式錯誤不必等到儲存
  const built = buildChanges(changed, draft);
  const live = "errors" in built ? built.errors : {};

  const onSave = async () => {
    const built = buildChanges(changed, draft);
    if ("errors" in built) {
      setErrors(built.errors);
      return;
    }
    setErrors({});
    // 先重讀：讀取之後在別處 (CLI、其他分頁) 改過的同一個設定，列出兩邊的值再決定
    let rows: Clash[] = [];
    if (!(await save.run(async () => {
      rows = configClash(changed, form, draftOf(groups, (await api<ConfigView>("/api/settings/config")).entries));
    }))) return;
    if (rows.length > 0) {
      reload();
      setClash(rows);
      return;
    }
    await write(built.changes);
  };
  const write = async (changes: ConfigChange[]) => {
    const need = startNeeded(changed);
    const commit = async () => {
      const ok = await save.run(() => api<ConfigSaved>("/api/settings/config", { method: "POST", body: { changes } }), need.length === 0 ? "已儲存" : need.some(gitlabKey) ? "已儲存；收緊的立即生效，其他套用後生效" : "已儲存；套用後才會生效");
      if (ok) {
        stored();
        setForm((f) => ({ ...f, base: draft }));
        onSaved();
        reload();
        features.reload();
        terms.reload();
      }
    };
    // 變更後會停止處理 GitLab 任務 (core 判斷)：先警告，仍可儲存
    if (GITLAB_FORMS.includes(section)) {
      let check: ConfigCheck | null = null;
      const ok = await save.run(async () => {
        check = await api<ConfigCheck>("/api/settings/config/check", { method: "POST", body: { changes } });
      });
      if (!ok) return;
      const c = check as ConfigCheck | null;
      if (c?.would_block) {
        setStopWarn({ message: c.message ?? "", run: () => void commit() });
        return;
      }
    }
    await commit();
  };
  const onCancel = async (r: Row) => {
    const keys = rowKeys(r).filter((k) => entries.get(k)?.pending);
    if (await cancel.run(async () => {
      for (const key of keys) await api("/api/settings/config/cancel", { method: "POST", body: { key } });
    })) reload();
  };
  // 沒有讀到資料：不顯示表單 (空白的欄位看起來像沒有設定)
  const failed = data === null && !loading ? error : null;
  const msg = save.error ?? cancel.error ?? (failed === null ? error : null);

  return (
    <>
      <MessageBar
        error={msg}
        notice={save.notice}
        onClose={
          save.error || cancel.error
            ? () => {
                save.setError(null);
                cancel.setError(null);
              }
            : undefined
        }
      />
      <div className="form" aria-busy={loading && !data ? true : undefined}>
        {head}
        {features.ready && off !== undefined && !features.on(off) && !groups.some((g) => g.rows.some((r) => r.key === FEATURE_KEYS[off])) && <FeatureOff setup={SETUP[off] !== undefined} />}
        {failed !== null && <LoadFailed error={failed} onRetry={reload} />}
        {failed === null && groups.map((g, i) => (
          <section key={i} id={groupId(section, i)} tabIndex={-1} className="fcard" aria-label={g.title}>
            <h3>{g.title}</h3>
            {/* 第一次載入：骨架 (不顯示空白的值) */}
            {!data && loading && <FormSkeleton rows={g.rows.length} />}
            {(data || !loading) && g.rows.map((r) => {
              const e = entryOf(r, entries);
              const setup = section === "features" ? setupOf(r.key, entries) : null;
              const guide = e === undefined || e.writable ? null : configGuide(r.key, draft[r.key] ?? "");
              const risk = e === undefined ? null : riskOf(r.key, draft[r.key] ?? "");
              const row = (
                <FormRow key={r.key} label={r.label} labelId={rowId(r.key)} error={errors[r.key] ?? live[r.key]} help={HELP[r.key]}>
                  <Control row={r} entry={setup !== null && !setup.ready ? { ...e!, writable: false } : e} value={draft[r.key] ?? ""} onChange={(v) => setForm((f) => ({ ...f, draft: { ...f.draft, [r.key]: v } }))} />
                  {guide !== null && <TerminalOnly guide={guide} own={guide.own} />}
                  {setup !== null && (
                    <span className="frow-t">
                      <a href={href({ page: "settings", section: setup.section })}>{setup.ready ? "連線設定" : "先完成連線設定"}</a>
                    </span>
                  )}
                  {r.key === "gitlab.bot_username" && (
                    <span className="frow-t">
                      <GitLabTokenLink base={typeof draft["gitlab.url"] === "string" ? draft["gitlab.url"] : null} />
                    </span>
                  )}
                  {r.key === "github.app_id" && (
                    <span className="frow-t">
                      <TokenLink href={GITHUB_APP_URL} label="建立 App" tip={APP_TIP} />
                    </span>
                  )}
                  {risk !== null && (
                    <span className="frow-w" role="status">
                      {risk}
                    </span>
                  )}
                  {e?.pending && (
                    <>
                      <span className="pend">
                        <Icon name="refresh" />
                        要確認
                        <Tip tone="info" text={pendingTip(e.proposed)} />
                      </span>
                      <PlainBtn className="linkbtn" busy={cancel.busy} onClick={() => void onCancel(r)}>
                        取消
                      </PlainBtn>
                      <TerminalOnly label="怎麼確認" guide={confirmGuide(r.key)} />
                    </>
                  )}
                </FormRow>
              );
              return TRIGGER_KEYS.includes(r.key) ? (
                <Fragment key={r.key}>
                  {row}
                  <TermsCallout view={terms.data} single settings={false} />
                </Fragment>
              ) : (
                row
              );
            })}
            {webui && <WebPassword />}
            {webui && <WebCert />}
          </section>
        ))}
        {section === "general" && <BrowserNotify />}
        {webui && <SessionCards />}
        {section === "db" && features.on("db") && <DbPairCard />}
        {section === "db" && features.on("db") && <DbForward />}
      </div>
      <ClashConfirm
        rows={clash}
        onCancel={() => setClash([])}
        onConfirm={() => {
          setClash([]);
          const built = buildChanges(changed, draft);
          if ("changes" in built) void write(built.changes);
        }}
      />
      <Dialog open={stopWarn !== null} title="停止處理 GitLab 任務" onClose={() => setStopWarn(null)}>
        <div className="dialog-b">
          <Callout kind="warning" actions={<LegalLink />}>
            <Txt value={stopWarn?.message} />
          </Callout>
        </div>
        <div className="dialog-f">
          <Btn
            primary
            onClick={() => {
              const run = stopWarn?.run;
              setStopWarn(null);
              run?.();
            }}
          >
            仍要儲存
          </Btn>
          <button type="button" className="btn" onClick={() => setStopWarn(null)} autoFocus>
            取消
          </button>
        </div>
      </Dialog>
      {groups.some((g) => g.rows.some((r) => writable(r.key))) && (
        <SaveBar
          dirty={dirty}
          count={changed.length}
          busy={save.busy}
          onSave={() => void onSave()}
          onReset={() => {
            setForm({ base, draft: base });
            setErrors({});
          }}
        />
      )}
    </>
  );
}

/** 可觸發 GitLab 任務的名單 (觸發者)：下方顯示條款風險的警告 */
const TRIGGER_KEYS = ["gitlab.trigger_users", "gitlab.mr.trigger_users", "gitlab.issue.trigger_users"];

/** db 轉送的預設主機 port (同 `uran db forward`) */
export const DB_FORWARD_PORT = 15432;

const DB_FORWARD_HELP =
  "把內建的 PostgreSQL 轉到主機的 127.0.0.1，用 TablePlus、DBeaver 或 psql 開啟。\n帳號 agent_db_user，資料庫 agent_db。\n暫時轉送到期後停止；永久轉送在重啟後仍會轉送。停用資料庫時一併移除。";

/** 資料庫分頁：轉送到主機 (暫時或永久；預設關閉) */
function DbForward() {
  const api = useHostApi();
  const host = useHost();
  const can = useCanConfigure();
  const dbThere = `永久轉送寫在設定，${useWhere()}`;
  const fwd = useApi<ForwardView[]>("/api/forwards", POLL);
  const act = useAction();
  const [port, setPort] = useState(String(DB_FORWARD_PORT));
  useVolatile(port !== String(DB_FORWARD_PORT));
  const [portErr, setPortErr] = useState<string | null>(null);
  const [ask, setAsk] = useState<"temporary" | "permanent" | "stop" | null>(null);
  /** 按下的那顆 (只有它轉圈)：永久轉送或停止某個 port */
  const [doing, setDoing] = useState<"permanent" | number | null>(null);
  const current = (fwd.data ?? []).filter((f) => f.db);
  const n = Number(port);
  const facts: [string, ReactNode][] = [
    ["轉送", `PostgreSQL → 127.0.0.1:${port}`],
    ["帳號", "agent_db_user (資料庫 agent_db)"],
    ["內容", "由 agent 寫入：不要在工具裡執行看不懂的 SQL"],
  ];
  const pick = (kind: "temporary" | "permanent") => {
    const e = forwardable(n) && /^\d+$/.test(port) ? null : "1024–65535";
    setPortErr(e);
    if (!e) setAsk(kind);
  };
  const start = async (minutes: number, permanent: boolean) => {
    await api("/api/forwards/db", { method: "POST", body: { port: n, minutes, permanent } });
    fwd.reload();
  };
  const stop = (f: ForwardView) => {
    setDoing(f.port);
    void act
      .run(() => api("/api/forwards/stop", { method: "POST", body: stopBody(f) }), f.permanent ? `已停止轉送 ${f.port} 並從設定移除` : `已停止轉送 ${f.port}`)
      .then(() => fwd.reload());
  };
  return (
    <section className="fcard" aria-label="轉送到主機">
      <h3>
        轉送到主機
        <InfoTip id="db-forward-help" text={DB_FORWARD_HELP} />
      </h3>
      <MessageBar error={act.error ?? fwd.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <FormRow label="密碼" labelId="db-password">
        <TerminalOnly label="怎麼取得" guide={DB_URL} />
      </FormRow>
      {current.map((f) => (
        <FormRow key={f.port} label="轉送中" labelId={`db-fwd-${f.port}`}>
          <ForwardAt f={f} onChanged={fwd.reload} />
          <span className={f.permanent ? "env-period" : "env-period dim"}>{forwardPeriod(f)}</span>
          {f.active ? <Dot tone="ok">轉送中</Dot> : <Dot tone="warn">尚未開始</Dot>}
          {!f.active && f.error && <Tip text={`${clean(f.error)}；每 30 秒重試`} />}
          <Btn disabled={act.busy || (!can && f.permanent)} title={!can && f.permanent ? dbThere : undefined} busy={act.busy && doing === f.port} onClick={() => (f.permanent ? setAsk("stop") : stop(f))} aria-label={`停止轉送 ${f.port}`}>
            停止
          </Btn>
        </FormRow>
      ))}
      {current.length === 0 && (
        <FormRow label="主機 port" labelId="db-fwd-port" error={portErr}>
          <input name="db_forward_port" className="inp mono" inputMode="numeric" aria-labelledby="db-fwd-port" value={port} onChange={(e) => setPort(e.target.value)} />
          <Btn disabled={act.busy} onClick={() => pick("temporary")}>
            暫時轉送
          </Btn>
          <Btn disabled={act.busy || !can} title={can ? undefined : dbThere} busy={act.busy && doing === "permanent"} onClick={() => pick("permanent")}>
            永久轉送
          </Btn>
        </FormRow>
      )}
      {ask === "temporary" && (
        <ReadOnlyScope on={false}>
        <MinutesDialog
          open
          title="暫時轉送資料庫"
          max={FORWARD_MAX}
          initial={30}
          confirmLabel="確認轉送"
          risk={{ headline: "主機上的程式都能連到這個 port，資料由 agent 寫入。", facts }}
          onClose={() => setAsk(null)}
          onSubmit={async (minutes) => {
            await start(minutes, false);
            act.setNotice(host === null ? `已轉送到 127.0.0.1:${n}` : "已轉送，位址在「轉送中」");
          }}
        />
        </ReadOnlyScope>
      )}
      <Confirm
        message={ask === "permanent" ? "永久轉送會一直放寬，重啟後仍會轉送。" : null}
        facts={ask === "permanent" ? [...facts, ["期間", "寫進設定，直到你停止或停用資料庫"]] : []}
        title="永久轉送資料庫"
        confirmLabel="確認永久轉送"
        danger
        onCancel={() => setAsk(null)}
        onConfirm={() => {
          setAsk(null);
          setDoing("permanent");
          void act.run(() => start(FORWARD_MAX, true), `已永久轉送到 127.0.0.1:${n}`);
        }}
      />
      <Confirm
        message={ask === "stop" ? "停止轉送資料庫並從設定移除？" : null}
        facts={[["之後", "重啟後不再轉送"]]}
        title="停止永久轉送"
        confirmLabel="停止並從設定移除"
        danger
        onCancel={() => setAsk(null)}
        onConfirm={() => {
          setAsk(null);
          const f = current.find((x) => x.permanent);
          if (f) stop(f);
        }}
      />
    </section>
  );
}

/** 每個 Secret 的用途 (說明 icon) */
const SECRET_HELP: Record<string, string> = {
  "anthropic-api-key": "設定後，Agent 改用 API key，不用 Claude 訂閱。",
  "claude-oauth-token": "Claude 訂閱的 OAuth token，也可以在容器內 /login。",
  "gitlab-bot-token": "GitLab bot 的 token，Agent 拿不到。",
  "github-app-key": "GitHub App 的私鑰，貼上下載的 .pem 檔全文。只留在主機，Agent 拿不到。",
};

/** 舊版直接交給 Agent 的 GitHub PAT：只在還存著時顯示 */
const OLD_PAT_HELP = "舊的 GitHub token，Agent 已經拿不到。刪除後也要到 GitHub 撤銷。";

const APP_TIP = "在 GitHub 建立 App，需要的權限已經選好；名稱要改成沒人用過的。\n建立後：\n1. 把 General 的 App ID 填到這裡。\n2. 在 Credentials 或 General 頁產生 private key，貼到「Secret」頁的 github-app-key。\n3. 把 App 安裝到要用的 repo。";

/** 建立 token 的外部連結 (新分頁) */
function TokenLink({ href, tip, label = "建立 token" }: { href: string; tip: string; label?: string }) {
  return (
    <span className="tok-link">
      <a href={href} target="_blank" rel="noopener noreferrer">
        {label}
      </a>
      <Tip tone="info" text={tip} />
    </span>
  );
}

/** GitLab bot token：依 `gitlab.url` 產生；網址未設定或不是 https 時不給連結 */
function GitLabTokenLink({ base }: { base: string | null }) {
  const href = gitlabTokenUrl(base);
  if (!href) return <span className="tok-link dim">設定 GitLab 網址後可建立 token</span>;
  return <TokenLink href={href} tip={`先用 bot 帳號登入 GitLab 再開啟，名稱已帶入。\nGenerate token 選 Fine-grained token，權限勾 ${GITLAB_FINE_GRAINED}。\n沒有 Fine-grained token 時，用 legacy token 的 api scope。`} />;
}

/** 日期 (`YYYY-MM-DD`) */
const dateOf = (s: string | null) => formatTime(s, false).slice(0, 10);

const SYNC_HELP = "勾選主機再儲存，就把值送過去：填了新值送新值，沒填送 manager 現有的值。\n只送這一次，之後改值要再勾選。\n值以 SSH 送到那台，存在它的硬碟，這裡讀不回來。manager 連不上時，那台照樣能用。";

/** 一個 Secret 在各台的狀態：manager 一行，其他主機各一行並可勾選同步 */
function SecretHosts({ name, own, there, targets, picked, can, busy, onToggle, remove }: { name: string; own: SecretView | undefined; there: Readonly<Record<string, SecretView[]>>; targets: readonly Target[]; picked: readonly string[]; /** manager 有值，或填了新值 */ can: boolean; busy: boolean; onToggle: (host: string) => void; remove: ReactNode }) {
  const why = useDownTip();
  const state = (s: SecretView | undefined) => (s?.set ? `設定於 ${dateOf(s.updated)}` : "未設定");
  return (
    <div className="sec-hosts" role="group" aria-label={`${name} 在各台主機`}>
      <div>
        <HostTag host={null} here />
        <span>{state(own)}</span>
        <span className="sec-more">{remove}</span>
      </div>
      {targets.map((t) => {
        const s = there[t.host]?.find((x) => x.name === name);
        return (
          <div key={t.host}>
            <label className="check">
              <input type="checkbox" aria-label={`${name} 同步至 ${t.host}`} checked={picked.includes(t.host)} disabled={busy || t.down || !can} onChange={() => onToggle(t.host)} />
              同步至 {t.host}
            </label>
            <span>{t.down ? "—" : there[t.host] === undefined ? "" : state(s)}</span>
            <span className="sec-more">
              {t.down ? <Tip tone="bad" text={why(t.host)} /> : !can ? "manager 還沒有值，先填入新值才能同步" : t.plain && picked.includes(t.host) ? <PlainNote host={t.host} id={`${name}-${t.host}`} /> : null}
            </span>
          </div>
        );
      })}
    </div>
  );
}

/** Secret：只寫；已設定的顯示設定日期，不回填、不顯示輸入的值 */
function Secrets({ onSaved }: { onSaved: () => void }) {
  const api = useHostApi();
  const locked = useReadOnly();
  const { data, error, reload } = useApi<SecretView[]>("/api/settings/secrets");
  const config = useApi<ConfigView>("/api/settings/config");
  const gitlabUrl = config.data?.entries.find((e) => e.key === "gitlab.url")?.value;
  const features = useFeatures();
  const empty = useMemo(() => Object.fromEntries(SECRET_NAMES.map((n) => [n, ""])) as Record<string, string>, []);
  const [draft, setDraft] = useState<Record<string, string>>(empty);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const save = useAction();
  const targets = useTargets({ name: "" });
  // 每個 Secret 各自勾選要同步的主機；預設不勾
  const [picks, setPicks] = useState<Record<string, readonly string[]>>({});
  // 其他主機有沒有設定 (不一定需要，只列出)
  const [there, setThere] = useState<Record<string, SecretView[]>>({});
  const up = targets.filter((t) => !t.down).map((t) => t.host);
  useEffect(() => {
    let gone = false;
    for (const h of up)
      apiOn(h)<SecretView[]>("/api/settings/secrets").then(
        (list) => !gone && setThere((s) => ({ ...s, [h]: list })),
        () => {},
      );
    return () => {
      gone = true;
    };
  }, [up.join(), data]);
  // 沒開的功能專用的不列；已設定的照列，才能更換
  const names = SECRET_NAMES.filter((n) => SECRET_FEATURE[n] === undefined || features.setUp(SECRET_FEATURE[n]) || data?.some((s) => s.name === n && s.set));
  const has = (n: string) => data?.some((s) => s.name === n && s.set) ?? false;
  // 之後連不上、或沒有值可送的不算
  const toOf = (n: string) => (draft[n] !== "" || has(n) ? targets.filter((t) => !t.down && picks[n]?.includes(t.host)).map((t) => t.host) : []);
  const typed = SECRET_NAMES.filter((n) => draft[n] !== "").length;
  const count = SECRET_NAMES.filter((n) => draft[n] !== "" || toOf(n).length > 0).length;
  const dirty = count > 0;
  // session 到期時立即清掉輸入的值 (不留在隱藏的頁面)
  useSecret(typed, () => setDraft(empty));

  const onSave = async () => {
    const local: Record<string, string> = {};
    for (const n of SECRET_NAMES) {
      const v = secretValue(n, draft[n]!);
      const e = v === "" ? null : checkSecret(v);
      if (e) local[n] = e;
    }
    setErrors(local);
    if (Object.keys(local).length > 0) return;
    await save.run(async () => {
      const sent: Sent = { ok: [], failed: [] };
      let saved = false;
      try {
        for (const n of SECRET_NAMES) {
          const value = secretValue(n, draft[n]!);
          const hosts = toOf(n);
          if (value === "" && hosts.length === 0) continue;
          const body = { name: n, value };
          if (value !== "") {
            await api("/api/settings/secrets", { method: "POST", body });
            saved = true;
          }
          const s = await sendTo(hosts, (at, host) => (value === "" ? copySecret(api, n, host) : at("/api/settings/secrets", { method: "POST", body })));
          sent.failed.push(...s.failed.map((f) => ({ host: `${f.host} 的 ${n}`, why: f.why })));
          sent.ok = [...new Set([...sent.ok, ...s.ok])];
          // 寫入成功的立即清掉 (記憶體中也不留)
          setDraft((d) => ({ ...d, [n]: "" }));
          // 沒送到的留著勾選，再儲存就再送一次
          setPicks((p) => ({ ...p, [n]: (p[n] ?? []).filter((h) => !s.ok.includes(h)) }));
        }
      } catch (e) {
        // 前面的已經存好，沒寫進的主機也要說
        if (sent.failed.length === 0) throw e;
        const why = e instanceof ApiError ? e.message : "請求失敗";
        save.setError(`${errorText(why) ?? why}。${sentText("前面的已儲存", sent).error}`);
        return;
      } finally {
        reload();
        onSaved();
      }
      const { notice, error } = sentText(saved ? "已儲存；套用後才會生效" : null, sent);
      save.setNotice(notice);
      save.setError(error);
    });
  };

  return (
    <>
      <MessageBar error={save.error ?? (data && error)} notice={save.notice} onClose={save.error ? () => save.setError(null) : undefined} />
      <div className="form">
        {!data && error !== null && <LoadFailed error={error} onRetry={reload} />}
        <section className="fcard" aria-label="Secret" hidden={!data && error !== null}>
          <h3>
            Secret {targets.length > 0 && <InfoTip id="secret-sync" text={SYNC_HELP} label="同步至其他主機的說明" />} <KeysThere />
          </h3>
          {!data && !error && <FormSkeleton rows={names.length} />}
          {data && names.map((n) => {
            const st = data.find((s) => s.name === n);
            const remove = st?.set ? <TerminalOnly label="怎麼刪除" guide={secretUnset(n)} /> : null;
            return (
              <FormRow key={n} label={n} labelId={rowId(n)} error={errors[n]} help={SECRET_HELP[n]}>
                <input
                  className="inp mono"
                  type="password"
                  aria-labelledby={rowId(n)}
                  name={n}
                  value={draft[n]}
                  disabled={locked}
                  maxLength={n === "github-app-key" ? 8192 : 4095}
                  placeholder={st?.set ? "輸入新值以更換" : "輸入新值"}
                  autoComplete="new-password"
                  spellCheck={false}
                  autoCapitalize="none"
                  onChange={(e) => setDraft((d) => ({ ...d, [n]: e.target.value }))}
                />
                <span className="frow-t dim sec-at">
                  {targets.length === 0 && (st?.set ? `設定於 ${dateOf(st.updated)}` : "未設定")}
                  {n === "gitlab-bot-token" && config.data && <GitLabTokenLink base={typeof gitlabUrl === "string" ? gitlabUrl : null} />}
                </span>
                {targets.length === 0 ? (
                  remove
                ) : (
                  <SecretHosts name={n} own={st} there={there} targets={targets} picked={toOf(n)} can={st?.set === true || draft[n] !== ""} busy={save.busy} onToggle={(h) => setPicks((p) => ({ ...p, [n]: p[n]?.includes(h) ? p[n].filter((x) => x !== h) : [...(p[n] ?? []), h] }))} remove={remove} />
                )}
              </FormRow>
            );
          })}
          {data?.some((s) => s.name === "github" && s.set) && (
            <FormRow label="github" labelId={rowId("github")} help={OLD_PAT_HELP}>
              <span className="frow-t">
                不再使用，請改用 <a href="#/settings/github">GitHub App</a>
              </span>
              <TerminalOnly label="怎麼刪除" guide={secretUnset("github")} />
            </FormRow>
          )}
        </section>
      </div>
      <SaveBar
        dirty={dirty}
        count={count}
        busy={save.busy}
        onSave={() => void onSave()}
        onReset={() => {
          setDraft(empty);
          setPicks({});
          setErrors({});
        }}
      />
    </>
  );
}

/** 重建 agent image 的指令 (docs/cli/README.md) */
const REBUILD_CMD = "uran start --rebuild";
const BREW_CMD = "brew update && brew upgrade uran";

/** 版本：agent image 超過 agent.image_max_age_days 時建議重建；Claude Code 有新版時可在這裡更新 */
function Version() {
  const api = useHostApi();
  // 更新要一兩分鐘：進行中時才即時更新這一頁
  const [live, setLive] = useState(false);
  const { data, error, loading, reload } = useApi<VersionView>("/api/settings/version", { poll: live });
  const updating = data?.claude_code_updating ?? false;
  useEffect(() => setLive(updating), [updating]);
  const act = useAction();
  const [asking, setAsking] = useState(false);
  const update = async () => {
    setAsking(false);
    await act.run(() => api("/api/system/update-claude", { method: "POST", body: {} }));
    reload();
  };
  const failed = data?.claude_code_update_error;
  const text = (v: string | null | undefined) => <span className="frow-t mono">{v ?? "—"}</span>;
  const built = data?.agent_image_built_ms;
  const stale = data?.agent_image_stale_days;
  return (
    <>
      <MessageBar error={act.error ?? (data && error)} onClose={act.error ? () => act.setError(null) : undefined} />
      <div className="form" aria-busy={loading && !data ? true : undefined}>
        {!data && error !== null && <LoadFailed error={error} onRetry={reload} />}
        <section className="fcard" aria-label="版本" hidden={!data && error !== null}>
          <h3>版本</h3>
          {loading && !data && <FormSkeleton rows={4} />}
          {(data || !loading) && (
            <>
            <FormRow label="uran" labelId="ver-uran">
              {text(data?.uran)}
              {data?.uran_update && (
                <>
                  <span className="tag warn">新版 {data.uran_update}</span>
                  {data.uran_homebrew ? (
                    <>
                      <InfoTip id="ver-uran-tip" text="在終端機執行右側的指令，再執行 uran start。" />
                      <span className="mono dim">{BREW_CMD}</span>
                      <CopyButton text={BREW_CMD} label="更新 uran 的指令" />
                    </>
                  ) : (
                    <span className="mono dim">github.com/puckwang/uran/releases</span>
                  )}
                </>
              )}
            </FormRow>
            <FormRow label="Claude Code" labelId="ver-claude-code">
              {text(data?.claude_code)}
              {data?.claude_code_pending && <span className="dim">{data.claude_code_pending} 已裝好，session 結束後換上</span>}
              {updating ? (
                <span className="ver-updating dim" role="status">
                  <Orbit /> 更新中
                </span>
              ) : (
                data?.claude_code_update && (
                  <>
                    <span className="tag warn">新版 {data.claude_code_update}</span>
                    <Btn success busy={act.busy} onClick={() => setAsking(true)}>
                      更新
                    </Btn>
                  </>
                )
              )}
              {!updating && failed && <BadText>上次更新失敗：{clean(errorText(failed) ?? failed)}。詳細在系統頁的 daemon log</BadText>}
            </FormRow>
            <FormRow label="Agent image" labelId="ver-image">
              <span className="frow-t">{built == null ? "—" : formatTime(new Date(built).toISOString(), false)}</span>
              {stale != null && (
                <>
                  <span className="tag warn">建議重建</span>
                  <InfoTip id="ver-image-tip" text={`系統套件或 Chromium 已安裝 ${stale} 天。在終端機執行 ${REBUILD_CMD}，兩者都會更新。`} />
                  <span className="mono dim">{REBUILD_CMD}</span>
                  <CopyButton text={REBUILD_CMD} label="重建的指令" />
                </>
              )}
            </FormRow>
            <FormRow label="上次檢查新版" labelId="ver-checked">
              <span className="frow-t">{data?.updates_checked_ms == null ? "還沒檢查" : formatTime(new Date(data.updates_checked_ms).toISOString(), false)}</span>
            </FormRow>
            </>
          )}
        </section>
      </div>
      <Confirm
        message={asking ? "更新 Claude Code？" : null}
        title="更新 Claude Code"
        confirmLabel="更新"
        facts={[
          ["時間", "約 1 到 2 分鐘，在背景進行"],
          ["開著的 session", "不中斷，結束後換上新版"],
          ["背景程式", "容器換上新版時，以 uran-bg 啟動的程式會停止"],
        ]}
        onCancel={() => setAsking(false)}
        onConfirm={() => void update()}
      />
    </>
  );
}

/** 設定的左側內層選單 + 右側內容；管理 Agent、管理環境是自己的頁面，排在私有 registry 之後，進去後仍顯示這個選單 */
/** 設定區 (選單加內容) 窄於這個寬度時，選單改為頂部的下拉 */
const SIDE_MIN = 760;

export function SettingsSide({ current, children }: { current: SettingsSection | "agents" | "environments"; children: ReactNode }) {
  const href = useHref();
  const { on } = useFeatures();
  const items = SECTIONS.filter((s) => sectionShown(s.id, current, on)).flatMap((s) => {
    const item = { key: s.id as SettingsSection | "agents" | "environments", label: s.label, href: href({ page: "settings", section: s.id }), sub: s.sub };
    if (s.id !== "registries") return [item];
    return [item, { key: "agents" as const, label: "管理 Agent", href: href({ page: "agents" }) }, { key: "environments" as const, label: "管理環境", href: href({ page: "environments" }) }];
  });
  // 平板：左側導覽已佔去寬度，選單改用下拉，內容才放得下
  const side = useRef<HTMLDivElement>(null);
  const tight = useTight(side, SIDE_MIN);
  return (
    <div ref={side} className={tight ? "side tight" : "side"}>
      <SubNav label="設定" current={current} items={items} drop={tight} />
      <div className="side-main">{children}</div>
    </div>
  );
}

export function Settings({ section }: { section: SettingsSection }) {
  const label = SECTIONS.find((s) => s.id === section)?.label ?? "";
  usePageDetail(label);
  const [saves, setSaves] = useState(0);
  const saved = () => setSaves((n) => n + 1);
  return (
    <div className="page">
      <PageTitle title="設定" />
      <SettingsSide current={section}>
        <h2 className="sr-only">{label}</h2>
        <RestartBanner saves={saves} />
        {isForm(section) && (
          <OwnScope>
            <ConfigForm key={section} section={section} onSaved={saved} head={section === "queue" ? <QueueAgents /> : section === "scan" ? <ScanRules /> : undefined} />
          </OwnScope>
        )}
        {section === "modes" && <WorkModes />}
        {section === "hosts" && <HostAccess />}
        {section === "rules" && <PermissionRules />}
        {section === "network" && <Network />}
        {section === "packages" && <Packages />}
        {section === "secrets" && (
          <KeysScope>
            <Secrets onSaved={saved} />
          </KeysScope>
        )}
        {section === "claude" && <ClaudeSettings />}
        {section === "registries" && <Registries />}
        {section === "mirror" && <Mirrors />}
        {section === "version" && <Version />}
      </SettingsSide>
    </div>
  );
}
