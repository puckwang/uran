import { useEffect, useMemo, useState, type FormEvent, type ReactNode } from "react";
import { api, ApiError } from "../api/client";
import { ECOSYSTEMS, type ConfigEntry, type ConfigSaved, type ConfigView, type Ecosystem, type NetworkEntry, type PackageEntry, type SecretView, type VersionView } from "../api/types";
import { Icon } from "../components/Icon";
import { Select } from "../components/Select";
import { Btn, Cmd, CmdBar, CmdSep, Confirm, Dialog, Dropdown, Empty, Field, Filters, MessageBar, PageTitle, Pager, SearchBox, Switch, Txt } from "../components/ui";
import { formatTime } from "../lib/format";
import { matchText, useFilteredPage } from "../lib/paging";
import { href, type SettingsSection } from "../lib/router";
import { buildChanges, changedRows, checkSecret, draftOf, FORMS, SECRET_NAMES, type Draft, type FormSection, type Row } from "../lib/settings";
import { useAction, useApi } from "../lib/useApi";
import { useSelection } from "../lib/useSelection";
import { checkDomain, checkPackage, isEcosystem } from "../lib/validate";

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
          {children}
          <MessageBar error={errors.form ?? null} />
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

function ListCommands({ onAdd, onRemove, canRemove, onRefresh }: { onAdd: () => void; onRemove: () => void; canRemove: boolean; onRefresh: () => void }) {
  return (
    <CmdBar>
      <Cmd icon="add" label="新增" onClick={onAdd} />
      <Cmd icon="x" label="移除" onClick={onRemove} disabled={!canRemove} />
      <CmdSep />
      <Cmd icon="refresh" label="重新整理" onClick={onRefresh} />
    </CmdBar>
  );
}

function Network() {
  const { data, error, loading, reload } = useApi<NetworkEntry[]>("/api/settings/network");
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
    });
    if (ok) sel.clear();
    reload();
  };

  return (
    <>
      <ListCommands onAdd={() => setAdding(true)} onRemove={remove} canRemove={sel.selected.size > 0 && !action.busy} onRefresh={reload} />
      <MessageBar error={action.error ?? error} onClose={action.error ? () => action.setError(null) : undefined} />
      <Filters>
        <SearchBox value={q} onChange={setQ} placeholder={NAME_FILTER} />
      </Filters>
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
  const { data, error, loading, reload } = useApi<PackageEntry[]>("/api/settings/packages");
  const [q, setQ] = useState("");
  const [ecoFilter, setEcoFilter] = useState<EcoFilter>("all");
  const view = useFilteredPage(data, { q, eco: ecoFilter }, byPackage);
  const rows = view.rows;
  const keyOf = (p: PackageEntry) => `${p.ecosystem}\u0000${p.name}`;
  const keys = useMemo(() => rows.map(keyOf), [rows]);
  const sel = useSelection(keys);
  const action = useAction();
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
    });
    if (ok) sel.clear();
    reload();
  };

  return (
    <>
      <ListCommands onAdd={() => setAdding(true)} onRemove={remove} canRemove={sel.selected.size > 0 && !action.busy} onRefresh={reload} />
      <MessageBar error={action.error ?? error} onClose={action.error ? () => action.setError(null) : undefined} />
      <Filters>
        <SearchBox value={q} onChange={setQ} placeholder={NAME_FILTER} />
        <Dropdown label="生態系" value={ecoFilter} options={ECO_OPTIONS} onChange={setEcoFilter} />
      </Filters>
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

/** 一列「名稱 | 控制項」；控制項與「待確認」在同一格垂直置中 */
function FormRow({ label, labelId, children, error }: { label: string; labelId: string; children: ReactNode; error?: string | null }) {
  return (
    <div className="frow">
      <span className="frow-k" id={labelId}>
        {label}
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
  return (
    <input
      className={k.t === "text" && k.mono ? "inp mono" : "inp"}
      aria-labelledby={labelId}
      name={row.key}
      value={String(value)}
      disabled={disabled}
      inputMode={k.t === "int" ? "numeric" : undefined}
      placeholder={k.t === "list" && k.inherit && value === "" ? (Array.isArray(entry?.value) ? "沒有人" : "同 GitLab 信任的使用者") : undefined}
      spellCheck={false}
      autoCapitalize="none"
      autoComplete="off"
      onChange={(e) => onChange(e.target.value)}
    />
  );
}

/** WebUI 的密碼：只顯示設定時間 */
function WebPassword() {
  const { data } = useApi<SecretView[]>("/api/settings/secrets");
  const st = data?.find((s) => s.name === "web-password");
  return (
    <FormRow label="密碼" labelId="set-web-password">
      <span className="frow-t">{st?.set ? formatTime(st.updated, false) : "—"}</span>
    </FormRow>
  );
}

/** 一般、Agent、GitLab、Auto、資料庫、WebUI：分組卡片的表單 */
function ConfigForm({ section }: { section: FormSection }) {
  const groups = FORMS[section];
  const readOnly = section === "webui";
  const { data, error, loading, reload } = useApi<ConfigView>("/api/settings/config");
  const entries = useMemo(() => new Map((data?.entries ?? []).map((e) => [e.key, e])), [data]);
  const base = useMemo(() => draftOf(groups, data?.entries ?? []), [groups, data]);
  const [draft, setDraft] = useState<Draft>(base);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const save = useAction();
  const cancel = useAction();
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
    const ok = await save.run(() => api<ConfigSaved>("/api/settings/config", { method: "POST", body: { changes: built.changes } }));
    if (ok) reload();
  };
  const onCancel = async (key: string) => {
    if (await cancel.run(() => api("/api/settings/config/cancel", { method: "POST", body: { key } }))) reload();
  };
  const msg = save.error ?? cancel.error ?? error;

  return (
    <>
      <MessageBar
        error={msg}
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
        {groups.map((g) => (
          <section key={g.title} className="fcard" aria-label={g.title}>
            <h3>{g.title}</h3>
            {g.rows.map((r) => {
              const e = entries.get(r.key);
              return (
                <FormRow key={r.key} label={r.label} labelId={rowId(r.key)} error={errors[r.key]}>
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
            })}
            {readOnly && <WebPassword />}
          </section>
        ))}
      </div>
      {!readOnly && (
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

  const onSave = async () => {
    const local: Record<string, string> = {};
    for (const n of SECRET_NAMES) {
      const v = draft[n]!;
      const e = v === "" ? null : checkSecret(v);
      if (e) local[n] = e;
    }
    setErrors(local);
    if (Object.keys(local).length > 0) return;
    await save.run(async () => {
      try {
        for (const n of SECRET_NAMES) {
          const value = draft[n]!;
          if (value === "") continue;
          await api("/api/settings/secrets", { method: "POST", body: { name: n, value } });
          // 寫入成功的立即清掉 (記憶體中也不留)
          setDraft((d) => ({ ...d, [n]: "" }));
        }
      } finally {
        reload();
      }
    });
  };

  return (
    <>
      <MessageBar error={save.error ?? error} onClose={save.error ? () => save.setError(null) : undefined} />
      <div className="form">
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
          {section === "version" && <Version />}
        </div>
      </div>
    </div>
  );
}
