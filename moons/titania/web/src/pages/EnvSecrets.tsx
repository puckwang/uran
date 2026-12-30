// 環境頁的「Agent 的 Secret」：給 Agent 的環境變數。新增、換值、改說明、移除；值存入後不能讀出。

import { KeysThere, useConfigurable, useReadOnly, useHostApi, useWhere } from "../lib/hosts";
import { useEffect, useMemo, useState, type FormEvent } from "react";
import { ApiError } from "../api/client";
import type { EnvironmentView, EnvSecretView } from "../api/types";
import { ApplyTo, LackedBy } from "../components/ApplyTo";
import { PauseBtn, PauseCmds, PauseState, usePausing, type PauseText } from "../components/Pausing";
import { Btn, Confirm, Dialog, Field, InfoTip, InlineError, MessageBar, RiskNote, Txt } from "../components/ui";
import { sendTo, sentText, usePicked, useTargets, type Sent } from "../lib/applyTo";
import { ABOUT_MAX, bypassesConnector, checkSecret, EMPTY_SECRET, type SecretForm } from "../lib/envSecrets";
import { clean } from "../lib/text";
import { useSecret } from "../lib/unsaved";
import { useSelection } from "../lib/useSelection";
import { useAction, useBusy, useLeft } from "../lib/useApi";

const HELP =
  "Agent 的指令用環境變數讀取，例如 $SENTRY_TOKEN。下一個回合生效。\nuran 會把結果中的值換成名稱，但擋不住刻意外流。";
const item = (s: EnvSecretView) => ({ label: clean(s.name), name: s.name, paused: s.paused === true });
const PAUSE: PauseText = {
  unit: "Secret",
  resume: [["之後", "下一個回合起，Agent 又拿得到"]],
  pause: () => ({ facts: [["之後", "下一個回合起，Agent 拿不到"]], notes: ["已啟動的程式仍保有它。要完全停用，請到發行的網站撤銷。"] }),
};

/** `secret` 為 null：新增。`valueOnly`：設定跟著別台，這裡只能填值 */
function SecretDialog({ env, secret, valueOnly, onClose, onSaved }: { env: EnvironmentView; secret: EnvSecretView | null; valueOnly: boolean; onClose: () => void; onSaved: (name: string, sent: Sent, gone: boolean) => void }) {
  const api = useHostApi();
  const [form, setForm] = useState<SecretForm>(secret ? { name: secret.name, value: "", about: secret.about } : EMPTY_SECRET);
  const [errors, setErrors] = useState<Partial<Record<keyof SecretForm, string>>>({});
  const [error, setError] = useState<string | null>(null);
  const targets = useTargets({ kind: "env_secret", environment: env.name, name: secret?.name ?? "" });
  const to = usePicked(targets);
  const { busy, run } = useBusy();
  const left = useLeft();
  useEffect(() => left.leave, []);
  useSecret(form.value === "" ? 0 : 1, () => setForm((f) => ({ ...f, value: "" })), false);
  const set = (k: keyof SecretForm) => (v: string) => {
    setForm((f) => ({ ...f, [k]: v }));
    setErrors((e) => ({ ...e, [k]: undefined }));
  };
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    // 貼上時常帶到頭尾的空白與換行
    const f = { ...form, value: form.value.trim(), about: form.about.trim() };
    const bad = checkSecret(f, env.secrets, secret !== null);
    if (secret && f.value === "" && (valueOnly || to.hosts.length > 0)) bad.value = valueOnly ? "填入值" : "要寫進其他主機，請填入值";
    setErrors(bad);
    const first = (["name", "value", "about"] as const).find((k) => bad[k]);
    if (first) {
      e.currentTarget.querySelector<HTMLElement>(`[name="secret_${first}"]`)?.focus();
      return;
    }
    void run(async () => {
      const gone = left.mark();
      setError(null);
      try {
        const body = { environment: env.name, name: f.name, about: f.about, value: f.value === "" ? null : f.value, create: secret === null };
        await api("/api/environments/secrets/set", { method: "POST", body });
        const sent = await sendTo(
          to.hosts,
          (there) => there("/api/environments/secrets/set", { method: "POST", body: { ...body, create: false } }),
          async (there) => (await there<EnvironmentView[]>("/api/environments")).some((e) => e.name === env.name && e.secrets.some((s) => s.name === f.name)),
        );
        onSaved(f.name, sent, gone());
      } catch (e) {
        if (!gone()) setError(e instanceof ApiError ? e.message : "請求失敗");
      }
    });
  };
  return (
    <Dialog open title={secret ? `修改 ${secret.name}` : "新增 Agent 的 Secret"} onClose={onClose}>
      <form aria-label="Secret" onSubmit={submit} noValidate>
        <div className="dialog-b">
          {!secret && (
            <Field label="名稱" error={errors.name}>
              <input name="secret_name" className="mono" value={form.name} maxLength={64} placeholder="SENTRY_TOKEN" aria-invalid={errors.name ? true : undefined} onChange={(e) => set("name")(e.target.value)} spellCheck={false} autoCapitalize="characters" autoComplete="off" />
            </Field>
          )}
          <Field label={secret ? "新的值" : "值"} error={errors.value}>
            <input
              name="secret_value"
              type="password"
              className="mono"
              value={form.value}
              placeholder={secret && !valueOnly ? "留空表示不換" : undefined}
              aria-invalid={errors.value ? true : undefined}
              onChange={(e) => set("value")(e.target.value)}
              spellCheck={false}
              autoCapitalize="none"
              autoComplete="new-password"
            />
          </Field>
          {!valueOnly && (
            <Field label="說明" error={errors.about} help="Agent 看得到，讓它知道用在哪裡、能做什麼。" htmlFor="secret-about">
              <input id="secret-about" name="secret_about" value={form.about} maxLength={ABOUT_MAX * 2} placeholder="查 Sentry 的錯誤，唯讀" aria-invalid={errors.about ? true : undefined} onChange={(e) => set("about")(e.target.value)} autoComplete="off" />
            </Field>
          )}
          <ApplyTo targets={targets} picked={to.hosts} toggle={to.toggle} disabled={busy} />
          {bypassesConnector(form) && <RiskNote headline="有 GitLab 或 GitHub 的 token 時，Agent 可以直接呼叫 API，不經過 uran 的核准與秘密掃描。" />}
          <RiskNote tone="plain" headline="Agent 讀得到值，處理不受信任的 MR、Issue 時也一樣。請用權限最小、可以撤銷的 token。" />
          <InlineError error={error} />
        </div>
        <div className="dialog-f">
          <Btn type="submit" primary busy={busy}>
            {secret ? "儲存" : "新增"}
          </Btn>
          <Btn onClick={onClose}>取消</Btn>
        </div>
      </form>
    </Dialog>
  );
}

export function EnvSecrets({ env, onReload }: { env: EnvironmentView; onReload: () => void }) {
  const api = useHostApi();
  /** 開啟的對話框：`new` 為新增 */
  const [editing, setEditing] = useState<EnvSecretView | "new" | null>(null);
  const [removing, setRemoving] = useState<EnvSecretView | null>(null);
  const act = useAction();
  const locked = useReadOnly();
  // 設定跟著別台：有哪些 Secret 由那台決定，值在這裡填
  const own = useConfigurable() === "own";
  const where = useWhere();
  const listed = own && !locked ? `有哪些 Secret ${where}` : undefined;
  const sel = useSelection(useMemo(() => env.secrets.map((x) => x.name), [env.secrets]));
  const picked = env.secrets.filter((x) => sel.selected.has(x.name));
  const pausing = usePausing({
    text: PAUSE,
    act,
    disabled: own,
    send: async (items: readonly ReturnType<typeof item>[], paused) => {
      await api("/api/environments/secrets/pause", { method: "POST", body: { environment: env.name, names: items.map((x) => x.name), paused } });
      return [];
    },
    onDone: (ok) => {
      if (ok) sel.clear();
      onReload();
    },
  });
  const remove = (s: EnvSecretView) =>
    void act
      .run(() => api("/api/environments/secrets/unset", { method: "POST", body: { environment: env.name, name: s.name } }), `已移除 ${clean(s.name)}`)
      .then(onReload);
  return (
    <section id="env-sec-secrets" tabIndex={-1} className="dsec" aria-label="Agent 的 Secret">
      <div className="env-ssh-h">
        <h2 className="ag-h">
          Agent 的 Secret <InfoTip id="env-secrets-help" text={HELP} label="Agent 的 Secret 的說明" /> <KeysThere />
        </h2>
        <div className="env-ssh-b">
          {picked.length > 0 && <PauseCmds buttons pausing={pausing} picked={picked.map(item)} />}
          <Btn onClick={() => setEditing("new")} disabled={act.busy || locked || own} title={listed}>
            新增 Secret
          </Btn>
        </div>
      </div>
      {env.secrets.length === 0 ? (
        <p className="env-note">沒有 Secret</p>
      ) : (
        <div className="tablewrap">
          <table className="grid t-cards" aria-label="Agent 的 Secret">
            <thead>
              <tr>
                <th className="cb">
                  <input type="checkbox" aria-label="全選" checked={sel.all} disabled={act.busy || locked || own} onChange={sel.toggleAll} />
                </th>
                <th>名稱</th>
                <th>說明</th>
                <th>狀態</th>
                <th>
                  <span className="sr-only">操作</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {env.secrets.map((s) => (
                <tr key={s.name} className={sel.selected.has(s.name) ? "picked" : undefined}>
                  <td className="cb">
                    <input type="checkbox" aria-label={`選取 ${clean(s.name)}`} disabled={act.busy || locked || own} checked={sel.selected.has(s.name)} onChange={() => sel.toggle(s.name)} />
                  </td>
                  <td data-label="名稱">
                    <Txt className="mono" value={s.name} />
                  </td>
                  <td className="ssh-fp t-full" data-label="說明">
                    {s.ready ? <Txt value={s.about} /> : <span className="c-warn">{own ? "還沒有值，Agent 拿不到" : "讀不到值，這個環境的 Agent 無法開始：請重新輸入或移除"}</span>}
                  </td>
                  <td data-label="狀態">
                    <PauseState paused={s.paused === true} on="使用中" />
                    <LackedBy item={{ kind: "env_secret", environment: env.name, name: s.name }} to={`#/environments/${env.name}?section=secrets`} />
                  </td>
                  <td className="ssh-act t-full">
                    <PauseBtn pausing={pausing} item={item(s)} />
                    <Btn className="sm" aria-label={`修改 ${clean(s.name)}`} disabled={act.busy || locked} onClick={() => setEditing(s)}>
                      修改
                    </Btn>
                    <Btn className="sm danger" aria-label={`移除 ${clean(s.name)}`} disabled={act.busy || locked || own} title={listed} onClick={() => setRemoving(s)}>
                      移除
                    </Btn>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {pausing.dialog}
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      {editing && (
        <SecretDialog
          env={env}
          secret={editing === "new" ? null : editing}
          valueOnly={own}
          onClose={() => setEditing(null)}
          onSaved={(name, sent, gone) => {
            // 等其他主機時已關掉：現在開著的是另一個
            if (!gone) setEditing(null);
            const { notice, error } = sentText(`已儲存 ${clean(name)}，下一個回合生效`, sent);
            act.setNotice(notice);
            act.setError(error);
            onReload();
          }}
        />
      )}
      <Confirm
        message={removing ? `移除 ${removing.name}？` : null}
        notes={["已啟動的程式仍保有它。要完全停用，請到發行的網站撤銷。"]}
        title="移除 Agent 的 Secret"
        confirmLabel="移除"
        danger
        onCancel={() => setRemoving(null)}
        onConfirm={() => {
          const s = removing;
          setRemoving(null);
          if (s) remove(s);
        }}
      />
    </section>
  );
}
