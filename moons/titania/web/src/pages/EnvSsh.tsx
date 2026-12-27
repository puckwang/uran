// 環境頁的「SSH 登入」：列出 key、加入主機 (填主機 → 核對指紋 → 把公鑰加到主機)、移除。私鑰不經瀏覽器。

import { KeysThere, useReadOnly, useHostApi } from "../lib/hosts";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { ApiError } from "../api/client";
import type { EnvironmentView, SshAdded, SshKeyView, SshScanned } from "../api/types";
import { Btn, Confirm, CopyButton, Dialog, Field, InfoTip, InlineError, MessageBar, RiskNote, Txt } from "../components/ui";
import { NAME_MAX, NAME_RULE } from "../lib/fields";
import { checkSshForm, EMPTY_SSH, splitSshHost, type SshForm } from "../lib/ssh";
import { clean } from "../lib/text";
import { useAction, useBusy, useLeft } from "../lib/useApi";

const HELP = "uran 為每台主機產生一把 key，Agent 用它登入，但讀不到私鑰。\n要匯入自己的 key，或讓一把 key 登入多台主機，用終端機的 uran ssh add。";

/** 要加進主機 authorized_keys 的一行 */
function PublicKey({ line }: { line: string }) {
  return (
    <div className="ssh-key">
      <pre className="mono" aria-label="公鑰">
        {clean(line)}
      </pre>
      <CopyButton text={line} label="公鑰" />
    </div>
  );
}

type Step = { at: "host" } | { at: "check"; scan: SshScanned } | { at: "done"; added: SshAdded };
const STEP_TITLE = { host: "1/3 填寫主機", check: "2/3 核對主機指紋", done: "3/3 把公鑰加到主機" } as const;

function AddDialog({ env, firstKey, onClose, onAdded }: { env: EnvironmentView; firstKey: boolean; onClose: () => void; onAdded: () => void }) {
  const api = useHostApi();
  const [form, setForm] = useState<SshForm>(EMPTY_SSH);
  const [errors, setErrors] = useState<Partial<Record<keyof SshForm, string>>>({});
  const [error, setError] = useState<string | null>(null);
  const [step, setStep] = useState<Step>({ at: "host" });
  const { busy, run } = useBusy();
  const left = useLeft();
  useEffect(() => left.leave, []);
  // 換步驟：焦點移到新步驟的標題 (第一次開啟時由 Dialog 移到第一個欄位)
  const heading = useRef<HTMLHeadingElement>(null);
  const shown = useRef(step.at);
  useEffect(() => {
    if (shown.current === step.at) return;
    shown.current = step.at;
    heading.current?.focus();
  }, [step.at]);
  const set = (k: keyof SshForm) => (v: string) => {
    setForm((f) => ({ ...f, [k]: v }));
    setErrors((e) => ({ ...e, [k]: undefined }));
  };
  const host = `${form.host}:${form.port}`;
  const login = `${form.user}@${host}`;
  const send = (fn: () => Promise<Step>) =>
    void run(async () => {
      const gone = left.mark();
      setError(null);
      try {
        const next = await fn();
        if (!gone()) setStep(next);
      } catch (e) {
        if (!gone()) setError(e instanceof ApiError ? e.message : "請求失敗");
      }
    });
  const scan = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    // 按 Enter 送出時還沒離開主機欄位
    const f = splitSshHost(form);
    setForm(f);
    const bad = checkSshForm(f, env.ssh);
    setErrors(bad);
    const first = (["user", "host", "port", "name"] as const).find((k) => bad[k]);
    if (first) {
      e.currentTarget.querySelector<HTMLElement>(`[name="ssh_${first}"]`)?.focus();
      return;
    }
    send(async () => ({ at: "check", scan: await api<SshScanned>("/api/environments/ssh/scan", { method: "POST", body: { host: `${f.host}:${f.port}` } }) }));
  };
  const add = (s: SshScanned) =>
    send(async () => {
      const body = { name: form.name, environment: env.name, user: form.user, host, host_key: s.host_key };
      try {
        return { at: "done", added: await api<SshAdded>("/api/environments/ssh/add", { method: "POST", body }) };
      } finally {
        // 失敗時也重新讀取：清單以 core 的現況為準
        onAdded();
      }
    });
  const input = (k: keyof SshForm, max: number, extra: { inputMode?: "numeric"; placeholder?: string } = {}) => (
    <input name={`ssh_${k}`} id={`ssh-${k}`} className="mono" value={form[k]} maxLength={max} aria-invalid={errors[k] ? true : undefined} onChange={(e) => set(k)(e.target.value)} spellCheck={false} autoCapitalize="none" autoComplete="off" {...extra} />
  );
  return (
    <Dialog open title="加入 SSH 主機" onClose={onClose}>
      <div className="dialog-b">
        <h3 className="ssh-step" ref={heading} tabIndex={-1}>
          {STEP_TITLE[step.at]}
        </h3>
        {step.at === "host" && (
          <form id="ssh-host-form" aria-label="SSH 主機" onSubmit={scan} noValidate>
            <Field label="登入帳號" error={errors.user}>
              {input("user", 32, { placeholder: "deploy" })}
            </Field>
            <div className="ssh-host">
              <Field label="主機" error={errors.host}>
                <input
                  name="ssh_host"
                  className="mono"
                  value={form.host}
                  maxLength={260}
                  placeholder="prod.example.com"
                  aria-invalid={errors.host ? true : undefined}
                  onChange={(e) => set("host")(e.target.value)}
                  onBlur={() => setForm(splitSshHost)}
                  spellCheck={false}
                  autoCapitalize="none"
                  autoComplete="off"
                />
              </Field>
              <Field label="port" error={errors.port}>
                {input("port", 5, { inputMode: "numeric" })}
              </Field>
            </div>
            <Field label="名稱" error={errors.name} help={`key 的名稱，也會寫在公鑰的註解。${NAME_RULE}`} htmlFor="ssh-name">
              {input("name", NAME_MAX, { placeholder: "prod" })}
            </Field>
          </form>
        )}
        {step.at === "check" && (
          <>
            <RiskNote
              headline="指紋和主機上的相同才加入。不同時，可能連到了別台主機。"
              facts={[
                ["主機", <Txt className="mono" value={host} />],
                ["指紋", <Txt className="mono" value={step.scan.fingerprint} />],
                ["登入為", <Txt className="mono" value={login} />],
                ["誰能登入", `環境 ${clean(env.name)} 的所有 Agent`],
              ]}
              notes={[
                firstKey && "這是第一把 key：之後所有環境的 Agent 都可以執行 ssh 指令並通知你 (原本不允許)；已自己設定過這個權限時不變。能登入哪裡仍只看各環境的清單。",
                step.scan.gitlab && "這是你設定的 GitLab 主機：Agent 以 SSH push 時不經過 uran 的秘密掃描與核准。",
              ]}
            />
            <p className="env-note">在主機上執行這個指令，可以看到它的指紋：</p>
            <HostCommand kind={step.scan.host_key.split(" ")[0] ?? ""} />
          </>
        )}
        {step.at === "done" && (
          <>
            <p>
              把這一行加到主機上 <Txt className="mono" value={form.user} /> 的 <code>~/.ssh/authorized_keys</code>，Agent 就能登入。
            </p>
            {step.added.key.authorized_key && <PublicKey line={step.added.key.authorized_key} />}
            <ul className="env-note ssh-notes">
              {step.added.start && <li>這個環境的簽章容器還沒啟動：先在終端機執行 uran start，Agent 才能使用。</li>}
              <li>貼上前可以在終端機執行 uran ssh list，核對公鑰相同。</li>
              <li>restrict 會關閉 port 轉送等功能，pty 保留終端機。</li>
            </ul>
          </>
        )}
        <InlineError error={error} />
      </div>
      <div className="dialog-f">
        {step.at === "host" && (
          <Btn type="submit" form="ssh-host-form" primary busy={busy}>
            下一步
          </Btn>
        )}
        {step.at === "check" && (
          <>
            <Btn primary busy={busy} onClick={() => add(step.scan)}>
              指紋相同，加入
            </Btn>
            <Btn
              disabled={busy}
              onClick={() => {
                setError(null);
                setStep({ at: "host" });
              }}
            >
              上一步
            </Btn>
          </>
        )}
        <Btn onClick={onClose}>{step.at === "done" ? "完成" : "取消"}</Btn>
      </div>
    </Dialog>
  );
}

/** 在主機上查指紋的指令 */
const KEY_FILE: Record<string, string> = { "ssh-ed25519": "ed25519", "ssh-rsa": "rsa" };

function HostCommand({ kind }: { kind: string }) {
  const cmd = `ssh-keygen -lf /etc/ssh/ssh_host_${KEY_FILE[kind] ?? "ecdsa"}_key.pub`;
  return (
    <div className="ssh-key">
      <pre className="mono" aria-label="查指紋的指令">
        {cmd}
      </pre>
      <CopyButton text={cmd} label="指令" />
    </div>
  );
}

/** `firstKey`：所有環境都還沒有 key */
export function EnvSsh({ env, firstKey, onReload }: { env: EnvironmentView; firstKey: boolean; onReload: () => void }) {
  const api = useHostApi();
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<SshKeyView | null>(null);
  const [showing, setShowing] = useState<SshKeyView | null>(null);
  const act = useAction();
  const locked = useReadOnly();
  const remove = (k: SshKeyView) =>
    void act
      .run(() => api("/api/environments/ssh/remove", { method: "POST", body: { name: k.name } }), `已移除 ${clean(k.name)}`)
      .then(onReload);
  return (
    <section id="env-sec-ssh" tabIndex={-1} className="dsec" aria-label="SSH 登入">
      <div className="env-ssh-h">
        <h2 className="ag-h">
          SSH 登入 <InfoTip id="env-ssh-help" text={HELP} label="SSH 登入的說明" /> <KeysThere />
        </h2>
        <Btn onClick={() => setAdding(true)} disabled={act.busy || locked}>
          加入主機
        </Btn>
      </div>
      {env.ssh.length === 0 ? (
        <p className="env-note">沒有主機</p>
      ) : (
        <div className="tablewrap">
          <table className="grid t-cards" aria-label="SSH 登入">
            <thead>
              <tr>
                <th>名稱</th>
                <th>能登入</th>
                <th>公鑰指紋</th>
                <th>
                  <span className="sr-only">操作</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {env.ssh.map((k) => (
                <tr key={k.name}>
                  <td data-label="名稱">
                    <Txt className="mono" value={k.name} />
                  </td>
                  <td data-label="能登入">
                    <Txt className="mono" value={k.destinations.join("、")} />
                  </td>
                  <td className="ssh-fp t-full" data-label="公鑰指紋">{k.fingerprint ? <Txt className="mono" value={k.fingerprint} /> : <span className="c-warn">私鑰讀不到，請移除後重新加入</span>}</td>
                  <td className="ssh-act t-full">
                    {k.authorized_key && (
                      <Btn className="sm" aria-label={`${clean(k.name)} 的公鑰`} onClick={() => setShowing(k)}>
                        公鑰
                      </Btn>
                    )}
                    <Btn className="sm danger" aria-label={`移除 ${clean(k.name)}`} disabled={act.busy || locked} onClick={() => setRemoving(k)}>
                      移除
                    </Btn>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      {adding && <AddDialog env={env} firstKey={firstKey} onClose={() => setAdding(false)} onAdded={onReload} />}
      <Dialog open={showing !== null} title={`${clean(showing?.name ?? "")} 的公鑰`} onClose={() => setShowing(null)}>
        <div className="dialog-b">
          <p>
            主機的 <code>~/.ssh/authorized_keys</code> 要有這一行：
          </p>
          <PublicKey line={showing?.authorized_key ?? ""} />
        </div>
        <div className="dialog-f">
          <Btn onClick={() => setShowing(null)}>關閉</Btn>
        </div>
      </Dialog>
      <Confirm
        message={removing ? `移除 ${removing.name}？Agent 不能再用它登入。` : null}
        facts={[
          ["不能再登入", <Txt className="mono" value={(removing?.destinations ?? []).join("、")} />],
          ["連線", "所有 Agent 的網路會中斷幾秒"],
        ]}
        notes={["主機 authorized_keys 裡的那一行要自己刪除。"]}
        title="移除 SSH 登入"
        confirmLabel="移除"
        danger
        onCancel={() => setRemoving(null)}
        onConfirm={() => {
          const k = removing;
          setRemoving(null);
          if (k) remove(k);
        }}
      />
    </section>
  );
}
