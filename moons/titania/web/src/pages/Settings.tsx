import { Fragment, useEffect, useMemo, useState, type FormEvent, type ReactNode } from "react";
import { api, ApiError } from "../api/client";
import { ECOSYSTEMS, type AuditPage, type ForwardView, type LearnView, type SessionItem, type ConfigEntry, type ConfigCheck, type ConfigSaved, type TermsView, type ConfigView, type Ecosystem, type LearnCandidate, type NetworkEntry, type PackageEntry, type SecretView, type VersionView } from "../api/types";
import { Icon } from "../components/Icon";
import { Callout } from "../components/Callout";
import { LegalLink, TermsCallout } from "../components/Terms";
import { Select } from "../components/Select";
import { POLL, useOverview } from "../components/OverviewContext";
import { BadText, InfoTip, Btn, Cmd, CmdBar, CmdSep, Confirm, Dialog, Dot, Dropdown, Empty, Field, Filters, LoadBar, InlineError, MessageBar, MinutesDialog, PageTitle, Pager, SearchBox, StartHint, StatusBar, Switch, Txt } from "../components/ui";
import { loginEventText, summaryFields } from "../lib/labels";
import { formatMs, formatTime, query } from "../lib/format";
import { ecoLabel, filterCandidates, headerState, hiddenPicked, isRisky, LEARN_ECO_OPTIONS, learnKey, pickedPackages, toggleVisible, type LearnEco } from "../lib/learn";
import { clean } from "../lib/text";
import { formatDuration, secondsLeft } from "../lib/usage";
import { FORWARD_MAX, forwardable, forwardPeriod } from "../lib/forwards";
import { matchText, useFilteredPage } from "../lib/paging";
import { href, type SettingsSection } from "../lib/router";
import { buildChanges, changedRows, checkSecret, draftOf, FORMS, HELP, SECRET_NAMES, splitList, startNeeded, toggleSubset, type Draft, type FormSection, type Row } from "../lib/settings";
import { useAction, useApi } from "../lib/useApi";
import { ClaudeSettings, Mirrors } from "./ClaudeSettings";
import { useSelection } from "../lib/useSelection";
import { checkDomain, checkMinutes, checkPackage, isEcosystem } from "../lib/validate";

const SECTIONS: { id: SettingsSection; label: string }[] = [
  { id: "general", label: "一般" },
  { id: "agent", label: "Agent" },
  { id: "gitlab", label: "GitLab" },
  { id: "auto", label: "Auto" },
  { id: "db", label: "資料庫" },
  { id: "webui", label: "WebUI" },
  { id: "network", label: "網路白名單" },
  { id: "packages", label: "套件白名單" },
  { id: "secrets", label: "Secret" },
  { id: "claude", label: "Claude" },
  { id: "mirror", label: "Mirror" },
  { id: "version", label: "版本" },
];

type Errors = Record<string, string | null | undefined>;

type EcoFilter = Ecosystem | "all";
const ECO_OPTIONS: readonly { value: EcoFilter; label: string }[] = [{ value: "all", label: "全部" }, ...ECOSYSTEMS.map((e) => ({ value: e, label: e }))];

const byDomain = (r: NetworkEntry, f: { q: string }) => matchText(r.domain, f.q);
const byPackage = (p: PackageEntry, f: { q: string; eco: EcoFilter }) => (f.eco === "all" || p.ecosystem === f.eco) && matchText(p.name, f.q);
const NAME_FILTER = "篩選名稱";

/**
 * 新增對話框的共用外框：送出、伺服器錯誤對應到欄位。
 * `wide` 回傳說明時 (含子網域、萬用字元等大範圍的項目)，先跳出確認對話框，確認後才送出 (與 CLI 的 `--yes` 一致)。
 */
function AddDialog({
  open,
  title,
  onClose,
  validate,
  wide,
  send,
  children,
  errors,
  setErrors,
}: {
  open: boolean;
  title: string;
  onClose: () => void;
  validate: () => Errors;
  wide?: () => string | null;
  send: () => Promise<unknown>;
  children: ReactNode;
  errors: Errors;
  setErrors: (e: Errors) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [ask, setAsk] = useState<string | null>(null);
  const close = () => {
    setAsk(null);
    onClose();
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const local = validate();
    setErrors(local);
    if (Object.values(local).some(Boolean)) return;
    const scope = wide?.() ?? null;
    if (scope !== null) setAsk(scope);
    else void commit(local);
  };
  const commit = async (local: Errors) => {
    setBusy(true);
    try {
      await send();
      close();
    } catch (err) {
      const msg = err instanceof ApiError ? err.message : "請求失敗";
      const field = err instanceof ApiError ? err.field : undefined;
      setErrors(field && field in local ? { [field]: msg } : { form: msg });
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <Dialog open={open} title={title} onClose={close}>
        <form onSubmit={submit} noValidate>
          <div className="dialog-b">
          {children}
          <InlineError error={errors.form ?? null} />
          </div>
          <div className="dialog-f">
            <button type="submit" className="btn pri" disabled={busy}>
              新增
            </button>
            <button type="button" className="btn" onClick={close}>
              取消
            </button>
          </div>
        </form>
      </Dialog>
      <Confirm
        message={open ? ask : null}
        title="確認範圍"
        confirmLabel="確認新增"
        onCancel={() => setAsk(null)}
        onConfirm={() => {
          setAsk(null);
          void commit(validate());
        }}
      />
    </>
  );
}

function ListCommands({ onAdd, onRemove, canRemove, onRefresh, refreshing, extra }: { onAdd: () => void; onRemove: () => void; canRemove: boolean; onRefresh: () => void; refreshing: boolean; extra?: ReactNode }) {
  return (
    <CmdBar>
      <Cmd icon="add" label="新增" onClick={onAdd} />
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

function Network() {
  const { data, error, loading, refreshing, reload } = useApi<NetworkEntry[]>("/api/settings/network");
  const [q, setQ] = useState("");
  const view = useFilteredPage(data, { q }, byDomain);
  const rows = view.rows;
  const keys = useMemo(() => rows.map((r) => r.domain), [rows]);
  const sel = useSelection(keys);
  const action = useAction();
  const [adding, setAdding] = useState(false);
  const [domain, setDomain] = useState("");
  const [sub, setSub] = useState(false);
  const [errors, setErrors] = useState<Errors>({});

  const close = () => {
    setAdding(false);
    setDomain("");
    setSub(false);
    setErrors({});
  };

  const remove = async () => {
    const ok = await action.run(async () => {
      for (const d of sel.selected) await api("/api/settings/network/remove", { method: "POST", body: { domain: d } });
    }, `已移除 ${sel.selected.size} 個網域`);
    if (ok) sel.clear();
    reload();
  };

  return (
    <>
      <ListCommands onAdd={() => setAdding(true)} onRemove={remove} canRemove={sel.selected.size > 0 && !action.busy} onRefresh={reload} refreshing={refreshing} />
      <MessageBar error={action.error ?? error} notice={action.notice} onClose={action.error ? () => action.setError(null) : undefined} />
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
              <th>網域</th>
              <th>範圍</th>
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 && <Empty cols={3} loading={loading} />}
            {rows.map((r) => (
              <tr key={r.domain} className={sel.selected.has(r.domain) ? "picked" : undefined}>
                <td className="cb">
                  <input type="checkbox" aria-label={`選取 ${r.domain}`} checked={sel.selected.has(r.domain)} onChange={() => sel.toggle(r.domain)} />
                </td>
                <td className="mono">
                  <Txt value={r.domain} />
                </td>
                <td>{r.include_subdomains ? "含子網域" : "精確"}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <Pager page={view.page} pages={view.pages} total={view.total} onPage={view.setPage} selected={sel.selected.size} />
      <AddDialog
        open={adding}
        title="新增網域"
        onClose={close}
        errors={errors}
        setErrors={setErrors}
        validate={() => ({ domain: checkDomain(domain) })}
        wide={() => (sub ? `允許 ${domain} 的所有子網域` : null)}
        send={async () => {
          await api("/api/settings/network", { method: "POST", body: { domain, include_subdomains: sub } });
          action.setNotice(`已新增 ${domain}`);
          reload();
        }}
      >
        <Field label="網域" error={errors.domain}>
          <input name="domain" className="mono" value={domain} onChange={(e) => setDomain(e.target.value)} placeholder="example.com" spellCheck={false} autoCapitalize="none" autoFocus />
        </Field>
        <label className="check">
          <input type="checkbox" checked={sub} onChange={(e) => setSub(e.target.checked)} />
          含子網域
        </label>
      </AddDialog>
    </>
  );
}

function Packages() {
  const { data, error, loading, refreshing, reload } = useApi<PackageEntry[]>("/api/settings/packages");
  const [q, setQ] = useState("");
  const [ecoFilter, setEcoFilter] = useState<EcoFilter>("all");
  const view = useFilteredPage(data, { q, eco: ecoFilter }, byPackage);
  const rows = view.rows;
  const keyOf = (p: PackageEntry) => `${p.ecosystem}\u0000${p.name}`;
  const keys = useMemo(() => rows.map(keyOf), [rows]);
  const sel = useSelection(keys);
  const action = useAction();
  const learn = useLearn(reload);
  const [adding, setAdding] = useState(false);
  const [eco, setEco] = useState<Ecosystem>("npm");
  const [name, setName] = useState("");
  const [errors, setErrors] = useState<Errors>({});

  const close = () => {
    setAdding(false);
    setName("");
    setErrors({});
  };

  const remove = async () => {
    const picked = rows.filter((p) => sel.selected.has(keyOf(p)));
    const ok = await action.run(async () => {
      for (const p of picked) await api("/api/settings/packages/remove", { method: "POST", body: { ecosystem: p.ecosystem, name: p.name } });
    }, `已移除 ${picked.length} 個套件`);
    if (ok) sel.clear();
    reload();
  };

  return (
    <>
      <ListCommands onAdd={() => setAdding(true)} onRemove={remove} canRemove={sel.selected.size > 0 && !action.busy} onRefresh={reload} refreshing={refreshing} extra={<LearnCommands learn={learn} />} />
      <MessageBar error={action.error ?? error} notice={action.notice ?? learn.act.notice} onClose={action.error ? () => action.setError(null) : undefined} />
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
              <th className="col-eco">生態系</th>
              <th>名稱</th>
              <th>範圍</th>
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 && <Empty cols={4} loading={loading} />}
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
                    <Txt value={p.name} />
                  </td>
                  <td>{p.name.includes("*") ? <span className="tag warn">萬用字元</span> : "精確"}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      <Pager page={view.page} pages={view.pages} total={view.total} onPage={view.setPage} selected={sel.selected.size} />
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
        <Field label="生態系" error={errors.ecosystem}>
          <Select name="ecosystem" label="生態系" value={eco} options={ECOSYSTEMS.map((x) => ({ value: x, label: x }))} onChange={setEco} />
        </Field>
        <Field label="名稱" error={errors.name}>
          <input name="name" className="mono" value={name} onChange={(e) => setName(e.target.value)} spellCheck={false} autoCapitalize="none" autoFocus />
        </Field>
      </AddDialog>
    </>
  );
}

/** 名稱旁的說明：滑鼠移上或鍵盤聚焦時顯示 */
/** 一列「名稱 | 控制項」；控制項與「待確認」在同一格垂直置中 */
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

/** 底部固定列：有修改才可按；送出中轉圈 */
function SaveBar({ dirty, busy, onSave, onReset }: { dirty: boolean; busy: boolean; onSave: () => void; onReset: () => void }) {
  return (
    <div className="savebar">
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

function Control({ row, entry, value, onChange }: { row: Row; entry: ConfigEntry | undefined; value: string | boolean; onChange: (v: string | boolean) => void }) {
  const disabled = entry?.writable !== true;
  const labelId = rowId(row.key);
  const k = row.kind;
  if (k.t === "bool") return <Switch label={row.label} checked={value === true} disabled={disabled} onChange={onChange} />;
  if (k.t === "choice") {
    // 伺服器的值不在選項中時照原樣顯示 (停用)
    const opts = k.options.some((o) => o.value === value) ? k.options : [...k.options, { value: String(value), label: String(value) }];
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
  if (k.t === "list") {
    // 清單：多行輸入框 (一行一項，也接受逗號或空白分隔)；行數隨項目增加
    const lines = String(value).split("\n").length;
    return (
      <textarea
        className="inp area mono"
        aria-labelledby={labelId}
        name={row.key}
        value={String(value)}
        disabled={disabled}
        rows={Math.min(10, Math.max(3, lines + 1))}
        placeholder={k.inherit && value === "" ? (Array.isArray(entry?.value) ? "沒有人" : "同 GitLab 信任的使用者") : "一行一項"}
        spellCheck={false}
        autoCapitalize="none"
        autoComplete="off"
        onChange={(e) => onChange(e.target.value)}
      />
    );
  }
  return (
    <input
      className={k.t === "text" && k.mono ? "inp mono" : "inp"}
      aria-labelledby={labelId}
      name={row.key}
      value={String(value)}
      disabled={disabled}
      inputMode={k.t === "int" ? "numeric" : undefined}
      spellCheck={false}
      autoCapitalize="none"
      autoComplete="off"
      onChange={(e) => onChange(e.target.value)}
    />
  );
}

const LEARN_MAX = 60;

/** 學習分鐘數：1..=60 的整數 */
export function checkLearnMinutes(s: string): string | null {
  return checkMinutes(s, LEARN_MAX);
}

/** 學習模式的狀態與操作 (操作在工具列，狀態與審查在工具列下方) */
function useLearn(onApplied: () => void) {
  const { data, reload } = useApi<LearnView>("/api/learn");
  const overview = useOverview();
  const act = useAction();
  const [asking, setAsking] = useState(false);
  const [discarding, setDiscarding] = useState(false);
  const [review, setReview] = useState<LearnCandidate[] | null>(null);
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
  const view = () => void act.run(async () => setReview(await api<LearnCandidate[]>("/api/learn/review")));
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

/** 學習模式的狀態 (關閉時不顯示)、審查表格與對話框 */
function LearnPanel({ learn }: { learn: Learn }) {
  const { data, review } = learn;
  if (!data) return null;
  const left = secondsLeft(data.until_ms);
  const tone = data.state === "active" ? "warn" : data.state === "review" ? "run" : "off";
  const text = data.state === "active" ? "進行中" : data.state === "review" ? "已結束，待勾選" : "關閉";
  return (
    <div className="pk-learn" role="region" aria-label="學習模式">
      {data.state !== "off" && (
        <StatusBar label="學習模式" error={learn.act.error}>
          <Dot tone={tone}>學習模式 {text}</Dot>
          {data.state === "active" && <span className="stbar-i">剩餘 {formatDuration(left)}</span>}
        </StatusBar>
      )}
      {data.state === "off" && <MessageBar error={learn.act.error} />}
      {review !== null && <LearnReview list={review} busy={learn.act.busy} onApply={learn.apply} onDiscard={() => learn.setDiscarding(true)} onCancel={() => learn.setReview(null)} />}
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
function LearnReview({ list, busy, onApply, onDiscard, onCancel }: { list: LearnCandidate[]; busy: boolean; onApply: (p: { ecosystem: Ecosystem; name: string }[]) => void; onDiscard: () => void; onCancel: () => void }) {
  const [eco, setEco] = useState<LearnEco>("all");
  const [q, setQ] = useState("");
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const visible = useMemo(() => filterCandidates(list, { eco, q }), [list, eco, q]);
  const head = headerState(visible, selected);
  const picked = pickedPackages(list, selected);
  const hidden = hiddenPicked(list, visible, selected);
  const risky = list.some(isRisky);
  const toggle = (k: string) =>
    setSelected((p) => {
      const n = new Set(p);
      if (n.has(k)) n.delete(k);
      else n.add(k);
      return n;
    });
  return (
    <div className="pk-review" role="group" aria-label="學到的套件">
      <div className="pk-review-bar">
        <SearchBox value={q} onChange={setQ} placeholder={NAME_FILTER} label="篩選套件名稱" />
        <Dropdown label="生態系" value={eco} options={LEARN_ECO_OPTIONS} onChange={setEco} />
        <span className="pk-review-sp" />
        <span className="pk-review-count" aria-live="polite">
          已選 {picked.length} / 共 {list.length}
          {hidden > 0 && ` (${hidden} 個不在篩選結果中)`}
        </span>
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
              return (
                <tr key={k} className={on ? "picked" : undefined}>
                  <td className="cb">
                    <input type="checkbox" aria-label={`選取 ${clean(c.name)}`} checked={on} onChange={() => toggle(k)} />
                  </td>
                  <td>
                    <Txt value={ecoLabel(c.ecosystem)} />
                  </td>
                  <td className="mono pk-col-name" title={clean(c.name)}>
                    <Txt value={c.name} />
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
                        疑似 typosquat：像 <Txt className="mono" value={c.similar_to} />
                      </span>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      <div className="pk-review-notes dim">
        {risky && <p>「全選」不會勾選疑似 typosquat 的套件；確認名稱無誤後請逐一勾選。</p>}
        <p>依賴關係分組尚未提供：Portia 只看得到請求，無法得知套件之間的依賴。</p>
      </div>
      <div className="pk-learn-f">
        <Btn primary busy={busy} disabled={picked.length === 0} onClick={() => onApply(picked)}>
          加入白名單 ({picked.length})
        </Btn>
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
  const { data, reload } = useApi<SessionItem[]>("/api/sessions");
  const logins = useApi<AuditPage>(`/api/audit/host${query({ days: 30, q: "", category: "logins", origin: "all", event: "", page: 1, size: 20 })}`);
  const act = useAction();
  const others = (data ?? []).filter((s) => !s.current).length;
  return (
    <>
      <section className="fcard" aria-label="Session">
        <h3>Session</h3>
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
            <Btn busy={act.busy} disabled={others === 0} onClick={() => void act.run(() => api("/api/sessions/revoke-others", { method: "POST" })).then(reload)}>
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
        <table className="grid set-logins">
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
                  <td>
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
    </FormRow>
  );
}

/** 一般、Agent、GitLab、Auto、資料庫、WebUI：分組卡片的表單 */
function ConfigForm({ section }: { section: FormSection }) {
  const groups = FORMS[section];
  const webui = section === "webui";
  const { data, error, loading, reload } = useApi<ConfigView>("/api/settings/config");
  const entries = useMemo(() => new Map((data?.entries ?? []).map((e) => [e.key, e])), [data]);
  const base = useMemo(() => draftOf(groups, data?.entries ?? []), [groups, data]);
  const [draft, setDraft] = useState<Draft>(base);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [startItems, setStartItems] = useState<string[]>([]);
  const save = useAction();
  const cancel = useAction();
  // 條款風險 (GitLab 分頁)：信任的使用者下方的警告；儲存前的檢查 (B)
  const terms = useApi<TermsView>(section === "gitlab" ? "/api/terms" : null, POLL);
  const [stopWarn, setStopWarn] = useState<{ message: string; run: () => void } | null>(null);
  // 讀取 (含儲存後重新讀取) 時以伺服器的值為準
  useEffect(() => {
    setDraft(base);
    setErrors({});
  }, [base]);

  const writable = (key: string) => entries.get(key)?.writable === true;
  const changed = changedRows(groups, writable, base, draft);
  const dirty = changed.length > 0;

  const onSave = async () => {
    const built = buildChanges(changed, draft);
    if ("errors" in built) {
      setErrors(built.errors);
      return;
    }
    setErrors({});
    const need = startNeeded(changed);
    const commit = async () => {
      const ok = await save.run(() => api<ConfigSaved>("/api/settings/config", { method: "POST", body: { changes: built.changes } }), need.length > 0 ? "已儲存；需要在終端機執行 uran start 才會生效" : "已儲存");
      if (ok) {
        setStartItems(need);
        reload();
        terms.reload();
      }
    };
    // 變更後會停止處理 GitLab 任務 (core 判斷)：先警告，仍可儲存
    if (section === "gitlab") {
      let check: ConfigCheck | null = null;
      const ok = await save.run(async () => {
        check = await api<ConfigCheck>("/api/settings/config/check", { method: "POST", body: { changes: built.changes } });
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
  const onCancel = async (key: string) => {
    if (await cancel.run(() => api("/api/settings/config/cancel", { method: "POST", body: { key } }))) reload();
  };
  const msg = save.error ?? cancel.error ?? error;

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
        {startItems.length > 0 && <StartHint items={startItems} />}
        {groups.map((g) => (
          <section key={g.title} className="fcard" aria-label={g.title}>
            <h3>{g.title}</h3>
            {g.rows.map((r) => {
              const e = entries.get(r.key);
              const row = (
                <FormRow key={r.key} label={r.label} labelId={rowId(r.key)} error={errors[r.key]} help={HELP[r.key]}>
                  <Control row={r} entry={e} value={draft[r.key] ?? ""} onChange={(v) => setDraft((d) => ({ ...d, [r.key]: v }))} />
                  {e?.pending && (
                    <>
                      <span className="pend">
                        <Icon name="refresh" />
                        待確認
                      </span>
                      <button type="button" className="linkbtn" disabled={cancel.busy} onClick={() => void onCancel(r.key)}>
                        取消
                      </button>
                    </>
                  )}
                </FormRow>
              );
              return TRUSTED_KEYS.includes(r.key) ? (
                <Fragment key={r.key}>
                  {row}
                  <TermsCallout view={terms.data} single settings={false} />
                </Fragment>
              ) : (
                row
              );
            })}
            {webui && <WebPassword />}
          </section>
        ))}
        {webui && <SessionCards />}
        {section === "db" && <DbForward enabled={entries.get("db.enabled")?.value === true} />}
      </div>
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
          busy={save.busy}
          onSave={() => void onSave()}
          onReset={() => {
            setDraft(base);
            setErrors({});
          }}
        />
      )}
    </>
  );
}

/** 可觸發 GitLab 任務的名單：下方顯示條款風險的警告 */
const TRUSTED_KEYS = ["gitlab.trusted_users", "gitlab.mr.trusted_users", "gitlab.issue.trusted_users"];

/** db 轉送的預設主機 port (同 `uran db forward`) */
export const DB_FORWARD_PORT = 15432;

const DB_FORWARD_HELP =
  "把內建 PostgreSQL 轉送到主機的 127.0.0.1 (給 TablePlus、DBeaver、psql 等工具)，預設關閉。帳號 agent_db_user、資料庫 agent_db；密碼不在網頁顯示，用終端機的 uran db url 取得。暫時轉送到期後自動停止，永久轉送寫進設定 (db.forward)，重啟後仍會轉送；停用資料庫時一併停止並移除。";

/** 資料庫分頁：轉送到主機 (暫時或永久；預設關閉) */
function DbForward({ enabled }: { enabled: boolean }) {
  const fwd = useApi<ForwardView[]>("/api/forwards", POLL);
  const act = useAction();
  const [port, setPort] = useState(String(DB_FORWARD_PORT));
  const [portErr, setPortErr] = useState<string | null>(null);
  const [ask, setAsk] = useState<"temporary" | "permanent" | "stop" | null>(null);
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
  const stop = (f: ForwardView) =>
    void act
      .run(() => api("/api/forwards/stop", { method: "POST", body: { port: f.port } }), f.permanent ? `已停止轉送 ${f.port} 並從設定移除` : `已停止轉送 ${f.port}`)
      .then(() => fwd.reload());
  return (
    <section className="fcard" aria-label="轉送到主機">
      <h3>
        轉送到主機
        <InfoTip id="db-forward-help" text={DB_FORWARD_HELP} />
      </h3>
      <MessageBar error={act.error ?? fwd.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      {current.map((f) => (
        <FormRow key={f.port} label="轉送中" labelId={`db-fwd-${f.port}`}>
          <span className="mono">127.0.0.1:{f.port}</span>
          <span className={f.permanent ? "env-period" : "env-period dim"}>{forwardPeriod(f)}</span>
          {f.active ? <Dot tone="ok">轉送中</Dot> : <Dot tone="warn">尚未開始</Dot>}
          <Btn disabled={act.busy} onClick={() => (f.permanent ? setAsk("stop") : stop(f))} aria-label={`停止轉送 ${f.port}`}>
            停止
          </Btn>
        </FormRow>
      ))}
      {current.length === 0 && (
        <FormRow label="主機 port" labelId="db-fwd-port" error={portErr}>
          <input name="db_forward_port" className="mono" inputMode="numeric" aria-labelledby="db-fwd-port" value={port} disabled={!enabled} onChange={(e) => setPort(e.target.value)} />
          <Btn disabled={!enabled || act.busy} onClick={() => pick("temporary")}>
            暫時轉送
          </Btn>
          <Btn disabled={!enabled || act.busy} onClick={() => pick("permanent")}>
            永久轉送
          </Btn>
          {!enabled && <span className="frow-t">資料庫未啟用</span>}
        </FormRow>
      )}
      {ask === "temporary" && (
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
            act.setNotice(`已轉送到 127.0.0.1:${n}`);
          }}
        />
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

/** 日期 (`YYYY-MM-DD`) */
const dateOf = (s: string | null) => formatTime(s, false).slice(0, 10);

/** Secret：只寫；已設定的顯示設定日期，不回填、不顯示輸入的值 */
function Secrets() {
  const { data, error, reload } = useApi<SecretView[]>("/api/settings/secrets");
  const empty = useMemo(() => Object.fromEntries(SECRET_NAMES.map((n) => [n, ""])) as Record<string, string>, []);
  const [draft, setDraft] = useState<Record<string, string>>(empty);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const save = useAction();
  const dirty = SECRET_NAMES.some((n) => draft[n] !== "");
  // 儲存過的 Secret：agent 容器與 core daemon 在下次 uran start 才拿到新值
  const [startItems, setStartItems] = useState<string[]>([]);

  const onSave = async () => {
    const local: Record<string, string> = {};
    for (const n of SECRET_NAMES) {
      const v = draft[n]!;
      const e = v === "" ? null : checkSecret(v);
      if (e) local[n] = e;
    }
    setErrors(local);
    if (Object.keys(local).length > 0) return;
    const saved: string[] = [];
    await save.run(async () => {
      try {
        for (const n of SECRET_NAMES) {
          const value = draft[n]!;
          if (value === "") continue;
          await api("/api/settings/secrets", { method: "POST", body: { name: n, value } });
          saved.push(n);
          // 寫入成功的立即清掉 (記憶體中也不留)
          setDraft((d) => ({ ...d, [n]: "" }));
        }
      } finally {
        // 部分失敗時，已寫入的也要提醒
        if (saved.length > 0) setStartItems((prev) => [...new Set([...prev, ...saved])]);
        reload();
      }
    }, "已儲存；需要在終端機執行 uran start 才會生效");
  };

  return (
    <>
      <MessageBar error={save.error ?? error} notice={save.notice} onClose={save.error ? () => save.setError(null) : undefined} />
      <div className="form">
        {startItems.length > 0 && <StartHint items={startItems} />}
        <section className="fcard" aria-label="Secret">
          <h3>Secret</h3>
          {SECRET_NAMES.map((n) => {
            const st = data?.find((s) => s.name === n);
            return (
              <FormRow key={n} label={n} labelId={rowId(n)} error={errors[n]}>
                <input
                  className="inp mono"
                  type="password"
                  aria-labelledby={rowId(n)}
                  name={n}
                  value={draft[n]}
                  placeholder={st?.set ? `••••••••  ${dateOf(st.updated)}` : "輸入新值"}
                  autoComplete="new-password"
                  spellCheck={false}
                  autoCapitalize="none"
                  onChange={(e) => setDraft((d) => ({ ...d, [n]: e.target.value }))}
                />
              </FormRow>
            );
          })}
        </section>
      </div>
      <SaveBar
        dirty={dirty}
        busy={save.busy}
        onSave={() => void onSave()}
        onReset={() => {
          setDraft(empty);
          setErrors({});
        }}
      />
    </>
  );
}

/** 版本：唯讀；agent image 超過 agent.image_max_age_days 時以警示色顯示天數 */
function Version() {
  const { data, error, loading } = useApi<VersionView>("/api/settings/version");
  const text = (v: string | null | undefined) => <span className="frow-t mono">{v ?? "—"}</span>;
  const built = data?.agent_image_built_ms;
  const stale = data?.agent_image_stale_days;
  return (
    <>
      <MessageBar error={error} />
      <div className="form" aria-busy={loading && !data ? true : undefined}>
        <section className="fcard" aria-label="版本">
          <h3>版本</h3>
          <FormRow label="uran" labelId="ver-uran">
            {text(data?.uran)}
          </FormRow>
          <FormRow label="Claude Code" labelId="ver-claude-code">
            {text(data?.claude_code)}
          </FormRow>
          <FormRow label="Playwright" labelId="ver-playwright">
            {text(data?.playwright)}
          </FormRow>
          <FormRow label="Chromium" labelId="ver-chromium">
            {text(data?.chromium)}
          </FormRow>
          <FormRow label="Agent image" labelId="ver-image">
            <span className="frow-t">{built == null ? "—" : formatTime(new Date(built).toISOString(), false)}</span>
            {stale != null && <span className="pend">{stale} 天前</span>}
          </FormRow>
        </section>
      </div>
    </>
  );
}

export function Settings({ section }: { section: SettingsSection }) {
  return (
    <div className="page">
      <PageTitle icon="gear" title="設定" />
      <div className="side">
        <nav className="subnav" aria-label="設定">
          {SECTIONS.map((s) => (
            <a key={s.id} href={href({ page: "settings", section: s.id })} className={s.id === section ? "on" : undefined} aria-current={s.id === section ? "page" : undefined}>
              {s.label}
            </a>
          ))}
        </nav>
        <div className="side-main">
          {isForm(section) && <ConfigForm key={section} section={section} />}
          {section === "network" && <Network />}
          {section === "packages" && <Packages />}
          {section === "secrets" && <Secrets />}
          {section === "claude" && <ClaudeSettings />}
          {section === "mirror" && <Mirrors />}
          {section === "version" && <Version />}
        </div>
      </div>
    </div>
  );
}
