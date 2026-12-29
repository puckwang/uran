// 環境頁的「SSH 登入」：列出 key、加入主機 (填主機 → 核對指紋 → 把公鑰加到主機)、修改、移除。
// 私鑰只在修改時由使用者貼上才經過瀏覽器，存入後不能讀出。

import { KeysThere, useReadOnly, useHostApi } from "../lib/hosts";
import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { ApiError } from "../api/client";
import type { EnvironmentView, SshAdded, SshEdited, SshKeyView, SshProblem, SshScanned } from "../api/types";
import { PauseBtn, PauseCmds, PauseState, usePausing, type PauseText } from "../components/Pausing";
import { Btn, Confirm, CopyButton, Dialog, Field, InfoTip, InlineError, MessageBar, RiskNote, Txt } from "../components/ui";
import { NAME_MAX, NAME_RULE } from "../lib/fields";
import { checkPrivateKey, checkSshForm, EMPTY_SSH, splitSshHost, sshFormOf, type SshForm } from "../lib/ssh";
import { clean } from "../lib/text";
import { useSecret } from "../lib/unsaved";
import { useSelection } from "../lib/useSelection";
import { useAction, useBusy, useLeft } from "../lib/useApi";

const HELP = "uran 為每台主機產生一把 key，Agent 用它登入，但讀不到私鑰。\n要用自己的 key，加入後按「修改」貼上。\n讓一把 key 登入多台主機，用終端機的 uran ssh add。";
const item = (k: SshKeyView) => ({ label: clean(k.name), name: k.name, paused: k.paused === true });
const CUT: [string, string] = ["連線", "所有 Agent 的網路會中斷幾秒"];
const PAUSE: PauseText = {
  unit: "SSH 登入",
  resume: [["之後", "Agent 可以再用它登入"], CUT],
  pause: () => ({ facts: [["之後", "Agent 不能再用它登入，已登入的會斷線"], CUT] }),
};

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

type FormErrors = Partial<Record<keyof SshForm, string>>;
interface FieldsProps {
  form: SshForm;
  errors: FormErrors;
  onForm: (fn: (f: SshForm) => SshForm) => void;
  onClear: (k: keyof SshForm) => void;
}

function SshInput({ k, max, inputMode, placeholder, onBlur, form, errors, onForm, onClear }: FieldsProps & { k: keyof SshForm; max: number; inputMode?: "numeric"; placeholder?: string; onBlur?: () => void }) {
  return (
    <input
      name={`ssh_${k}`}
      id={k === "name" ? "ssh-name" : undefined}
      className="mono"
      value={form[k]}
      maxLength={max}
      inputMode={inputMode}
      placeholder={placeholder}
      aria-invalid={errors[k] ? true : undefined}
      onChange={(e) => {
        const v = e.target.value;
        onForm((f) => ({ ...f, [k]: v }));
        onClear(k);
      }}
      onBlur={onBlur}
      spellCheck={false}
      autoCapitalize="none"
      autoComplete="off"
    />
  );
}

/** 帳號、主機、port */
function LoginFields(p: FieldsProps) {
  return (
    <>
      <Field label="登入帳號" error={p.errors.user}>
        <SshInput {...p} k="user" max={32} placeholder="deploy" />
      </Field>
      <div className="ssh-host">
        <Field label="主機" error={p.errors.host}>
          <SshInput {...p} k="host" max={260} placeholder="prod.example.com" onBlur={() => p.onForm(splitSshHost)} />
        </Field>
        <Field label="port" error={p.errors.port}>
          <SshInput {...p} k="port" max={5} inputMode="numeric" />
        </Field>
      </div>
    </>
  );
}

function NameField(p: FieldsProps) {
  return (
    <Field label="名稱" error={p.errors.name} help={`key 的名稱，也會寫在公鑰的註解。${NAME_RULE}`} htmlFor="ssh-name">
      <SshInput {...p} k="name" max={NAME_MAX} placeholder="prod" />
    </Field>
  );
}

const GITLAB_NOTE = "這是你設定的 GitLab 主機：Agent 以 SSH push 時不經過 uran 的秘密掃描與核准。";
const START_NOTE = "這個環境的簽章容器還沒啟動：先在終端機執行 uran start，Agent 才能使用。";

/** 送出後焦點移到第一個有問題的欄位；沒有問題時回 false */
function focusFirst(form: HTMLElement, bad: FormErrors): boolean {
  const first = (["user", "host", "port", "name"] as const).find((k) => bad[k]);
  if (first) form.querySelector<HTMLElement>(`[name="ssh_${first}"]`)?.focus();
  return first !== undefined;
}

type Step = { at: "host" } | { at: "check"; scan: SshScanned } | { at: "done"; added: SshAdded };
const STEP_TITLE = { host: "1/3 填寫主機", check: "2/3 核對主機指紋", done: "3/3 把公鑰加到主機" } as const;

function AddDialog({ env, firstKey, onClose, onAdded }: { env: EnvironmentView; firstKey: boolean; onClose: () => void; onAdded: () => void }) {
  const api = useHostApi();
  const [form, setForm] = useState<SshForm>(EMPTY_SSH);
  const [errors, setErrors] = useState<FormErrors>({});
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
  const clear = (k: keyof SshForm) => setErrors((e) => ({ ...e, [k]: undefined }));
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
    if (focusFirst(e.currentTarget, bad)) return;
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
  return (
    <Dialog open title="加入 SSH 主機" onClose={onClose}>
      <div className="dialog-b">
        <h3 className="ssh-step" ref={heading} tabIndex={-1}>
          {STEP_TITLE[step.at]}
        </h3>
        {step.at === "host" && (
          <form id="ssh-host-form" aria-label="SSH 主機" onSubmit={scan} noValidate>
            <LoginFields form={form} errors={errors} onForm={setForm} onClear={clear} />
            <NameField form={form} errors={errors} onForm={setForm} onClear={clear} />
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
                step.scan.gitlab && GITLAB_NOTE,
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
              {step.added.start && <li>{START_NOTE}</li>}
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

type NewKey = "keep" | "generate" | "paste";
const NEW_KEY: { value: NewKey; label: string }[] = [
  { value: "keep", label: "不換" },
  { value: "generate", label: "由 uran 產生新的" },
  { value: "paste", label: "貼上私鑰" },
];
type EditStep = { at: "form" } | { at: "check"; scan: SshScanned } | { at: "done"; edited: SshEdited };

const problemText = (p: SshProblem, was: string): string =>
  ({
    egress: "已儲存，但沒有套用：在終端機執行 uran start。之前的連線可能還在。",
    load: "簽章容器還沒載入 key，uran 會再試。一直不能登入時，請再換一把。",
    old_file: `舊的私鑰檔刪不掉：在終端機執行 uran ssh remove ${was}。`,
  })[p];

/** 修改：主機或 port 改變時抓指紋，和原本固定的不同才要核對 */
function EditDialog({ env, ssh, onClose, onChanged, onSaved }: { env: EnvironmentView; ssh: SshKeyView; onClose: () => void; onChanged: () => void; onSaved: (notice: string) => void }) {
  const api = useHostApi();
  // 開啟時的值：儲存後清單重新讀取，這裡不跟著變
  const [old] = useState(() => ({ key: ssh, form: sshFormOf(ssh) }));
  const [form, setForm] = useState<SshForm>(old.form ?? { ...EMPTY_SSH, name: ssh.name });
  // 私鑰讀不到時只能換
  const [newKey, setNewKey] = useState<NewKey>(ssh.fingerprint ? "keep" : "generate");
  const [pasted, setPasted] = useState("");
  const [errors, setErrors] = useState<FormErrors & { key?: string }>({});
  const [error, setError] = useState<string | null>(null);
  const [step, setStep] = useState<EditStep>({ at: "form" });
  const { busy, run } = useBusy();
  const left = useLeft();
  useEffect(() => left.leave, []);
  useSecret(pasted === "" ? 0 : 1, () => setPasted(""), false);
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    if (step.at !== "form") heading.current?.focus();
  }, [step.at]);
  const clear = (k: keyof SshForm) => setErrors((e) => ({ ...e, [k]: undefined }));
  const was = old.form;
  const movedFrom = (f: SshForm) => was !== null && (f.host !== was.host || f.port !== was.port);
  const relogin = (f: SshForm) => was !== null && (movedFrom(f) || f.user !== was.user);
  const cuts = newKey !== "keep" || relogin(form);
  const host = `${form.host}:${form.port}`;

  /** `scan`：主機改變時抓到的 */
  const save = async (f: SshForm, scan: SshScanned | null, gone: () => boolean): Promise<EditStep | null> => {
    const login = relogin(f) ? { user: f.user, host: `${f.host}:${f.port}`, host_key: scan?.host_key ?? null } : null;
    const new_key = newKey === "keep" ? null : newKey === "generate" ? "generate" : { paste: pasted };
    try {
      const edited = await api<SshEdited>("/api/environments/ssh/edit", { method: "POST", body: { name: old.key.name, new_name: f.name, login, new_key } });
      // 換了 key、帳號，或換成另一台主機：那裡還沒有公鑰。沒有完全套用時也留著說明
      const more = new_key !== null || (was && f.user !== was.user) || (scan && !same(scan)) || edited.problems.length > 0;
      if (more && !gone()) return { at: "done", edited };
      onSaved([`已儲存 ${clean(f.name)}`, ...edited.problems.map((p) => problemText(p, clean(old.key.name))), ...(edited.start && login ? [START_NOTE] : [])].join("。"));
      return null;
    } finally {
      // 失敗時也重新讀取：清單以 core 的現況為準
      onChanged();
    }
  };
  const same = (s: SshScanned) => old.key.host_fingerprints.includes(s.fingerprint);
  const send = (fn: (gone: () => boolean) => Promise<EditStep | null>) =>
    void run(async () => {
      const gone = left.mark();
      setError(null);
      try {
        const next = await fn(gone);
        if (next && !gone()) {
          if (next.at === "done") setPasted("");
          setStep(next);
        }
      } catch (e) {
        if (!gone()) setError(e instanceof ApiError ? e.message : "請求失敗");
      }
    });
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = was ? splitSshHost(form) : form;
    setForm(f);
    const others = env.ssh.filter((k) => k.name !== old.key.name);
    const all = checkSshForm(f, others);
    const key = newKey === "paste" ? checkPrivateKey(pasted) : null;
    const bad = { ...(was ? all : all.name ? { name: all.name } : {}), ...(key ? { key } : {}) };
    setErrors(bad);
    if (focusFirst(e.currentTarget, bad)) return;
    if (key) {
      e.currentTarget.querySelector<HTMLElement>("textarea")?.focus();
      return;
    }
    if (f.name === old.key.name && newKey === "keep" && !relogin(f)) {
      onClose();
      return;
    }
    send(async (gone) => {
      if (!movedFrom(f)) return save(f, null, gone);
      const scan = await api<SshScanned>("/api/environments/ssh/scan", { method: "POST", body: { host: `${f.host}:${f.port}` } });
      // 抓指紋時按了取消：不儲存
      if (gone()) return null;
      return same(scan) && !scan.gitlab ? save(f, scan, gone) : { at: "check", scan };
    });
  };
  const fields = { form, errors, onForm: setForm, onClear: clear };
  return (
    <Dialog open title={`修改 ${old.key.name}`} onClose={onClose}>
      <div className="dialog-b">
        {step.at === "form" && (
          <form id="ssh-edit-form" aria-label="SSH 登入" onSubmit={submit} noValidate>
            {was ? (
              <LoginFields {...fields} />
            ) : (
              <p className="env-note">
                能登入 <Txt className="mono" value={old.key.destinations.join("、")} />。有多台主機時，在終端機用 uran ssh set 修改。
              </p>
            )}
            <NameField {...fields} />
            <fieldset className="radios">
              <legend className="field-l">換 key</legend>
              {NEW_KEY.filter((o) => o.value !== "keep" || old.key.fingerprint).map((o) => (
                <label key={o.value}>
                  <input type="radio" name="ssh_new_key" checked={newKey === o.value} onChange={() => setNewKey(o.value)} />
                  {o.label}
                </label>
              ))}
            </fieldset>
            {newKey === "paste" && (
              <Field label="私鑰" error={errors.key} help={"沒有密語的 OpenSSH 私鑰檔，貼上全部內容。請用專用的 key。\n內容會經過瀏覽器與 WebUI，存入後不能讀出。"} htmlFor="ssh-private">
                <textarea
                  id="ssh-private"
                  className="mono"
                  rows={5}
                  value={pasted}
                  placeholder="-----BEGIN OPENSSH PRIVATE KEY-----"
                  aria-invalid={errors.key ? true : undefined}
                  onChange={(e) => {
                    setPasted(e.target.value);
                    setErrors((x) => ({ ...x, key: undefined }));
                  }}
                  spellCheck={false}
                  autoCapitalize="none"
                  autoComplete="off"
                />
              </Field>
            )}
            {newKey !== "keep" && <p className="env-note">舊的 key 立刻失效。主機上有新的公鑰後，Agent 才能登入。</p>}
            {cuts && <p className="env-note">儲存時，所有 Agent 的網路會中斷幾秒。</p>}
          </form>
        )}
        {step.at === "check" && (
          <>
            <h3 className="ssh-step" ref={heading} tabIndex={-1}>
              核對主機指紋
            </h3>
            <RiskNote
              headline={same(step.scan) ? "指紋和原本的相同。" : "指紋和原本的不同。和主機上的相同才儲存。"}
              facts={[
                ["主機", <Txt className="mono" value={host} />],
                ["指紋", <Txt className="mono" value={step.scan.fingerprint} />],
                ["原本的指紋", <Txt className="mono" value={old.key.host_fingerprints.join("、")} />],
                ["登入為", <Txt className="mono" value={`${form.user}@${host}`} />],
              ]}
              notes={[step.scan.gitlab && GITLAB_NOTE]}
            />
            {!same(step.scan) && (
              <>
                <p className="env-note">在主機上執行這個指令，可以看到它的指紋：</p>
                <HostCommand kind={step.scan.host_key.split(" ")[0] ?? ""} />
              </>
            )}
          </>
        )}
        {step.at === "done" && (
          <>
            <h3 className="ssh-step" ref={heading} tabIndex={-1}>
              已儲存
            </h3>
            {step.edited.problems.length > 0 && <RiskNote headline={step.edited.problems.map((p) => problemText(p, clean(old.key.name))).join("")} />}
            <p>
              主機的{was && <> <Txt className="mono" value={form.user} /> 的</>} <code>~/.ssh/authorized_keys</code> 有這一行，Agent 才能登入：
            </p>
            {step.edited.key.authorized_key && <PublicKey line={step.edited.key.authorized_key} />}
            <ul className="env-note ssh-notes">
              {step.edited.start && <li>{START_NOTE}</li>}
              <li>貼上前可以在終端機執行 uran ssh list，核對公鑰相同。</li>
              <li>不再使用的那一行，要自己從主機刪除。</li>
            </ul>
          </>
        )}
        <InlineError error={error} />
      </div>
      <div className="dialog-f">
        {step.at === "form" && (
          <Btn type="submit" form="ssh-edit-form" primary busy={busy}>
            {movedFrom(form) ? "下一步" : "儲存"}
          </Btn>
        )}
        {step.at === "check" && (
          <>
            <Btn primary busy={busy} onClick={() => send((gone) => save(form, step.scan, gone))}>
              {same(step.scan) ? "儲存" : "指紋相同，儲存"}
            </Btn>
            <Btn
              disabled={busy}
              onClick={() => {
                setError(null);
                setStep({ at: "form" });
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
  const [editing, setEditing] = useState<SshKeyView | null>(null);
  const [showing, setShowing] = useState<SshKeyView | null>(null);
  const act = useAction();
  const locked = useReadOnly();
  const sel = useSelection(useMemo(() => env.ssh.map((x) => x.name), [env.ssh]));
  const picked = env.ssh.filter((x) => sel.selected.has(x.name));
  const pausing = usePausing({
    text: PAUSE,
    act,
    send: async (items: readonly ReturnType<typeof item>[], paused) => {
      const { start } = await api<{ start: boolean }>("/api/environments/ssh/pause", { method: "POST", body: { names: items.map((x) => x.name), paused } });
      return start ? ["在終端機執行 uran start 後才能登入"] : [];
    },
    onDone: (ok) => {
      if (ok) sel.clear();
      onReload();
    },
  });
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
        <div className="env-ssh-b">
          {picked.length > 0 && <PauseCmds buttons pausing={pausing} picked={picked.map(item)} />}
          <Btn onClick={() => setAdding(true)} disabled={act.busy || locked}>
            加入主機
          </Btn>
        </div>
      </div>
      {env.ssh.length === 0 ? (
        <p className="env-note">沒有主機</p>
      ) : (
        <div className="tablewrap">
          <table className="grid t-cards" aria-label="SSH 登入">
            <thead>
              <tr>
                <th className="cb">
                  <input type="checkbox" aria-label="全選" checked={sel.all} disabled={act.busy || locked} onChange={sel.toggleAll} />
                </th>
                <th>名稱</th>
                <th>能登入</th>
                <th>公鑰指紋</th>
                <th>狀態</th>
                <th>
                  <span className="sr-only">操作</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {env.ssh.map((k) => (
                <tr key={k.name} className={sel.selected.has(k.name) ? "picked" : undefined}>
                  <td className="cb">
                    <input type="checkbox" aria-label={`選取 ${clean(k.name)}`} disabled={act.busy || locked} checked={sel.selected.has(k.name)} onChange={() => sel.toggle(k.name)} />
                  </td>
                  <td data-label="名稱">
                    <Txt className="mono" value={k.name} />
                  </td>
                  <td data-label="能登入">
                    <Txt className="mono" value={k.destinations.join("、")} />
                  </td>
                  <td className="ssh-fp t-full" data-label="公鑰指紋">{k.fingerprint ? <Txt className="mono" value={k.fingerprint} /> : <span className="c-warn">私鑰讀不到，請按「修改」換一把 key</span>}</td>
                  <td data-label="狀態">
                    <PauseState paused={k.paused === true} on="使用中" />
                  </td>
                  <td className="ssh-act t-full">
                    <PauseBtn pausing={pausing} item={item(k)} />
                    {k.authorized_key && (
                      <Btn className="sm" aria-label={`${clean(k.name)} 的公鑰`} onClick={() => setShowing(k)}>
                        公鑰
                      </Btn>
                    )}
                    <Btn className="sm" aria-label={`修改 ${clean(k.name)}`} disabled={act.busy || locked} onClick={() => setEditing(k)}>
                      修改
                    </Btn>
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
      {pausing.dialog}
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      {adding && <AddDialog env={env} firstKey={firstKey} onClose={() => setAdding(false)} onAdded={onReload} />}
      {editing && (
        <EditDialog
          env={env}
          ssh={editing}
          onClose={() => setEditing(null)}
          onChanged={onReload}
          onSaved={(notice) => {
            // 這段時間可能已關閉，又打開另一個
            setEditing((now) => (now === editing ? null : now));
            act.setNotice(notice);
          }}
        />
      )}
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
