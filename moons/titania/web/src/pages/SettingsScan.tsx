// 設定 → 內容掃描：Agent 使用工具前要找的內容與命中時怎麼辦 (docs/web/screens.md「設定」)。檢查哪些工具在同一頁的表單。

import { useMemo, useState, type FormEvent } from "react";
import type { ScanRule, ScanTool, ScanTried } from "../api/types";
import { ApiError } from "../api/client";
import { useAgentList } from "../components/ChatDialogs";
import { PauseBtn, PauseState, usePausing, type PauseText } from "../components/Pausing";
import { Btn, Confirm, Dialog, Field, InfoTip, InlineError, LoadFailed, MessageBar, RiskNote, SelectField, Txt } from "../components/ui";
import { useHostApi } from "../lib/hosts";
import { actionLabels, actionRisk, checkScan, EMPTY_SCAN, exceptions, formOf, marks, NAME_MAX, PATTERN_MAX, ruleOf, SCAN_TOOLS, TOOL_LABEL, TRY_MAX, type ScanForm } from "../lib/scan";
import { clean } from "../lib/text";
import { useVolatile } from "../lib/unsaved";
import { useAction, useApi, useBusy, useLeft } from "../lib/useApi";

const PATH = "/api/settings/tool-scan";
const HELP = "Agent 使用工具前，先看要送出的內容有沒有這些文字，例如你的 Email 或電話。\n命中時照規則擋下、問你，或執行後通知你。\n規則也可以改成檢查讀到的內容。\n儲存後，下一次使用工具就生效。";
const NAME_HELP = "命中時 Agent 會看到名稱，例如「公司 Email」。不要寫要找的內容。";
const TEXT_HELP = "不分大小寫，也會找 %40、\\u0040、hex、base64 等寫法。\n寫完整的 Email 或電話；只寫名字會命中一般文字。";
const REGEX_HELP = "Rust regex 的語法，分大小寫，要不分時在開頭加 (?i)。\n不支援 lookahead 與 backreference。";
const READ_HELP = "擋下：移除那一行，不給 Agent 看。\n需核准：Agent 照常看到，之後 push、留言等對外的動作都要你核准。\n通知：提醒 Agent 不要照做，並寫在對話裡。";
const PAUSE: PauseText = { unit: "規則", resume: [["之後", "命中時照規則處理"]], pause: () => null };

const toggle = <T,>(list: readonly T[], x: T): T[] => (list.includes(x) ? list.filter((y) => y !== x) : [...list, x]);

/** 試一段文字：標出命中的部分 */
function TryIt({ form }: { form: ScanForm }) {
  const api = useHostApi();
  const [text, setText] = useState("");
  const [result, setResult] = useState<{ text: string; hits: [number, number][] } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { busy, run } = useBusy();
  const rule = ruleOf(form);
  const long = new TextEncoder().encode(text).length > TRY_MAX;
  const test = () =>
    void run(async () => {
      setError(null);
      setResult(null);
      try {
        const r = await api<ScanTried>(`${PATH}/try`, { method: "POST", body: { pattern: rule.pattern, regex: rule.regex, except: rule.except, text } });
        setResult({ text, hits: r.hits });
      } catch (e) {
        setError(e instanceof ApiError ? e.message : "請求失敗");
      }
    });
  return (
    <div className="scan-try">
      <Field label="試一段文字" error={long ? `最多 ${TRY_MAX} bytes` : null}>
        <textarea
          name="scan_text"
          className="mono"
          rows={2}
          value={text}
          spellCheck={false}
          placeholder="貼上一段文字，看會不會命中"
          onChange={(e) => {
            setText(e.target.value);
            setResult(null);
          }}
        />
      </Field>
      <Btn className="sm" busy={busy} disabled={text === "" || rule.pattern === "" || long} onClick={test}>
        試試看
      </Btn>
      <InlineError error={error} />
      <div role="status">
        {result && (result.hits.length === 0 ? "沒有命中" : `命中 ${result.hits.length} 處`)}
        {result && result.hits.length > 0 && <p className="mono scan-hits">{marks(result.text, result.hits).map((x, i) => (x.hit ? <mark key={i}>{clean(x.text)}</mark> : <span key={i}>{clean(x.text)}</span>))}</p>}
      </div>
    </div>
  );
}

function RuleDialog({ old, rules, onClose, onSaved }: { old: ScanRule | null; rules: readonly ScanRule[]; onClose: () => void; onSaved: (name: string) => void }) {
  const api = useHostApi();
  const agents = useAgentList();
  const [first] = useState<ScanForm>(() => (old ? formOf(old) : EMPTY_SCAN));
  const [form, setForm] = useState<ScanForm>(first);
  const [errors, setErrors] = useState<ReturnType<typeof checkScan>>({});
  const [error, setError] = useState<string | null>(null);
  useVolatile(JSON.stringify(form) !== JSON.stringify(first));
  const { busy, run } = useBusy();
  const left = useLeft();
  const set = (over: Partial<ScanForm>) => {
    setForm((f) => ({ ...f, ...over }));
    setErrors((e) => ({ ...e, ...Object.fromEntries(Object.keys(over).map((k) => [k, undefined])) }));
  };
  /** 已移除的 Agent 還在規則裡時也列出來，才能取消 */
  const names = [...new Set([...(agents.names ?? []), ...first.agents])];
  const risk = actionRisk(form.action, form.results);
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const bad = checkScan(form, old?.name ?? null, rules);
    setErrors(bad);
    const at = (["name", "pattern", "except", "tools"] as const).find((k) => bad[k]);
    if (at) {
      const el = e.currentTarget.querySelector<HTMLElement>(`[name="scan_${at}"]`);
      el?.closest("details")?.setAttribute("open", "");
      el?.focus();
      return;
    }
    void run(async () => {
      const gone = left.mark();
      setError(null);
      try {
        const rule = ruleOf(form);
        await api(`${PATH}/save`, { method: "POST", body: { old: old?.name ?? null, rule } });
        onSaved(rule.name);
      } catch (x) {
        if (!gone()) setError(x instanceof ApiError ? x.message : "請求失敗");
      }
    });
  };
  const input = { className: "mono", spellCheck: false, autoCapitalize: "none", autoComplete: "off" } as const;
  return (
    <Dialog open title={old ? "修改規則" : "新增規則"} onClose={onClose}>
      <form aria-label="掃描規則" onSubmit={submit} noValidate>
        <div className="dialog-b">
          <Field label="名稱" error={errors.name} help={NAME_HELP} htmlFor="scan-name">
            <input id="scan-name" name="scan_name" value={form.name} maxLength={NAME_MAX} placeholder="我的 Email" aria-invalid={errors.name ? true : undefined} onChange={(e) => set({ name: e.target.value })} autoComplete="off" />
          </Field>
          <SelectField
            label="比對方式"
            value={form.regex ? "regex" : "text"}
            options={[
              { value: "text", label: "文字" },
              { value: "regex", label: "Regex" },
            ]}
            onChange={(v) => set({ regex: v === "regex", pattern: form.pattern })}
          />
          <Field label="要找的內容" error={errors.pattern} help={form.regex ? REGEX_HELP : TEXT_HELP} htmlFor="scan-pattern">
            <input id="scan-pattern" name="scan_pattern" {...input} value={form.pattern} maxLength={PATTERN_MAX} placeholder={form.regex ? "09[0-9]{2}-?[0-9]{3}-?[0-9]{3}" : "me@example.com"} aria-invalid={errors.pattern ? true : undefined} onChange={(e) => set({ pattern: e.target.value })} />
          </Field>
          <SelectField
            label="檢查"
            value={form.results ? "in" : "out"}
            options={[
              { value: "out", label: "Agent 送出的內容" },
              { value: "in", label: "Agent 讀到的內容" },
            ]}
            onChange={(v) => set({ results: v === "in", tools: form.tools })}
          />
          <SelectField label="命中時" help={form.results ? READ_HELP : undefined} value={form.action} options={(["block", "ask", "notify"] as const).map((a) => ({ value: a, label: actionLabels(form.results)[a] }))} onChange={(action) => set({ action })} />
          {risk && <RiskNote headline={risk} />}
          <TryIt form={form} />
          <details className="scan-more" open={first.agents.length > 0 || first.tools !== null || first.except !== ""}>
            <summary>範圍與例外</summary>
            <fieldset className="scan-set">
              <legend className="field-l">
                只查這些 Agent <InfoTip id="scan-agents-help" text="都不選時，所有 Agent 都查。" label="只查這些 Agent 的說明" />
              </legend>
              {agents.error && agents.names === null && <LoadFailed error={agents.error} onRetry={agents.reload} />}
              {names.map((a) => (
                <label key={a} className="check">
                  <input type="checkbox" checked={form.agents.includes(a)} onChange={() => set({ agents: toggle(form.agents, a) })} />
                  <Txt value={a} />
                </label>
              ))}
            </fieldset>
            {!form.results && <fieldset className="scan-set">
              <legend className="field-l">檢查哪些地方</legend>
              <label className="check">
                <input type="checkbox" name="scan_tools" checked={form.tools === null} onChange={(e) => set({ tools: e.target.checked ? null : SCAN_TOOLS.filter((t) => t !== "files") })} />
                和這一頁的設定相同
              </label>
              {form.tools !== null &&
                SCAN_TOOLS.map((t: ScanTool) => (
                  <label key={t} className="check">
                    <input type="checkbox" checked={form.tools!.includes(t)} onChange={() => set({ tools: toggle(form.tools!, t) })} />
                    {TOOL_LABEL[t]}
                  </label>
                ))}
              {errors.tools && (
                <span className="field-e" role="alert">
                  {errors.tools}
                </span>
              )}
            </fieldset>}
            <Field label="例外" error={errors.except} help={"這些寫法不算命中，一行一個。\n例如 noreply@example.com。"} htmlFor="scan-except">
              <textarea id="scan-except" name="scan_except" {...input} rows={2} value={form.except} aria-invalid={errors.except ? true : undefined} onChange={(e) => set({ except: e.target.value })} />
            </Field>
          </details>
          <InlineError error={error} />
        </div>
        <div className="dialog-f">
          <Btn type="submit" primary busy={busy}>
            {old ? "儲存" : "新增"}
          </Btn>
          <Btn onClick={onClose}>取消</Btn>
        </div>
      </form>
    </Dialog>
  );
}

function Scope({ rule }: { rule: ScanRule }) {
  const parts = [rule.agents.length === 0 ? "所有 Agent" : rule.agents.join("、"), ...(rule.results ? ["讀到的內容"] : []), ...(rule.tools === null ? [] : [`只查${rule.tools.map((t) => TOOL_LABEL[t]).join("、")}`]), ...(rule.except.length === 0 ? [] : [`${exceptions(rule.except.join("\n")).length} 個例外`])];
  return <Txt value={parts.join("；")} />;
}

export function ScanRules() {
  const api = useHostApi();
  const { data, error, initial, reload } = useApi<ScanRule[]>(PATH);
  const [editing, setEditing] = useState<ScanRule | "new" | null>(null);
  const [removing, setRemoving] = useState<ScanRule | null>(null);
  const act = useAction();
  const items = useMemo(() => (data ?? []).map((r) => ({ label: r.name, paused: r.paused, rule: r })), [data]);
  const pausing = usePausing({
    text: PAUSE,
    act,
    send: async (list, paused) => {
      for (const { label } of list) {
        const rule = data?.find((r) => r.name === label);
        if (rule) await api(`${PATH}/save`, { method: "POST", body: { old: rule.name, rule: { ...rule, paused } } });
      }
      return [];
    },
    onDone: () => reload(),
  });
  const remove = (r: ScanRule) => void act.run(() => api(`${PATH}/remove`, { method: "POST", body: { name: r.name } }), `已移除 ${clean(r.name)}`).then(reload);
  return (
    <section className="fcard scan-card" aria-label="掃描規則">
      <div className="scan-h">
        <h3>
          要找的內容 <InfoTip id="scan-help" text={HELP} label="內容掃描的說明" />
        </h3>
        <Btn onClick={() => setEditing("new")} disabled={data === null || act.busy}>
          新增規則
        </Btn>
      </div>
      {data === null ? (
        <div className="scan-b">{error && !initial ? <LoadFailed error={error} onRetry={reload} /> : <span className="skel skel-line" aria-hidden="true" />}</div>
      ) : data.length === 0 ? (
        <p className="scan-b dim">沒有規則，不查 Agent 送出的內容</p>
      ) : (
        <div className="tablewrap">
          <table className="grid t-cards" aria-label="掃描規則">
            <thead>
              <tr>
                <th>名稱</th>
                <th>內容</th>
                <th>命中時</th>
                <th>範圍</th>
                <th>狀態</th>
                <th>
                  <span className="sr-only">操作</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {items.map((x) => (
                <tr key={x.label}>
                  <td data-label="名稱">
                    <Txt value={x.label} />
                  </td>
                  <td className="ssh-fp t-full" data-label="內容">
                    {x.rule.regex && <span className="dim">Regex </span>}
                    <Txt className="mono" value={x.rule.pattern} />
                  </td>
                  <td data-label="命中時">{actionLabels(x.rule.results)[x.rule.action]}</td>
                  <td className="ssh-fp t-full" data-label="範圍">
                    <Scope rule={x.rule} />
                  </td>
                  <td data-label="狀態">
                    <PauseState paused={x.paused} on="使用中" />
                  </td>
                  <td className="ssh-act t-full">
                    <Btn className="sm" aria-label={`修改 ${clean(x.label)}`} disabled={act.busy} onClick={() => setEditing(x.rule)}>
                      修改
                    </Btn>
                    <PauseBtn pausing={pausing} item={x} />
                    <Btn className="sm danger" aria-label={`移除 ${clean(x.label)}`} disabled={act.busy} onClick={() => setRemoving(x.rule)}>
                      移除
                    </Btn>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <MessageBar error={act.error ?? (data && error)} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      {pausing.dialog}
      {editing !== null && (
        <RuleDialog
          old={editing === "new" ? null : editing}
          rules={data ?? []}
          onClose={() => setEditing(null)}
          onSaved={(name) => {
            act.setNotice(editing === "new" ? `已新增 ${name}` : `已儲存 ${name}`);
            setEditing(null);
            reload();
          }}
        />
      )}
      <Confirm
        message={removing ? `移除 ${removing.name}？` : null}
        title="移除規則"
        confirmLabel="移除"
        danger
        facts={[["之後", "不再找這個內容。只想停一陣子，可以改用「暫停」"]]}
        onCancel={() => setRemoving(null)}
        onConfirm={() => {
          const r = removing;
          setRemoving(null);
          if (r) remove(r);
        }}
      />
    </section>
  );
}
