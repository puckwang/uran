// 環境頁的「機密檔案」：Agent 在唯讀的 /secrets/<檔名> 讀。新增、更換、選擇要遮蔽的值、移除；內容存入後不能讀出。

import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { ApiError } from "../api/client";
import type { EnvironmentView, FileKeys, SecretFileView } from "../api/types";
import { ApplyTo, LackedBy } from "../components/ApplyTo";
import { PauseBtn, PauseCmds, PauseState, usePausing, type PauseText } from "../components/Pausing";
import { Btn, Confirm, Dialog, Field, InfoTip, InlineError, MessageBar, RiskNote, Txt } from "../components/ui";
import { sendTo, sentText, usePicked, useTargets, type Sent } from "../lib/applyTo";
import { base64 } from "../lib/base64";
import { checkFile, choices, isMasked, sizeError, suggestName, type Choice } from "../lib/envSecretFiles";
import { ABOUT_MAX } from "../lib/envSecrets";
import { KeysThere, useConfigurable, useHostApi, useReadOnly, useWhere } from "../lib/hosts";
import { clean } from "../lib/text";
import { useSecret } from "../lib/unsaved";
import { useSelection } from "../lib/useSelection";
import { formatBytes } from "../lib/usage";
import { useAction, useBusy, useLeft } from "../lib/useApi";

const HELP = "整份檔案給 Agent 的程式讀，例如 .env、憑證、私鑰。Agent 在 /secrets/<檔名> 讀，不能修改。立即生效。\n最大 64 KiB。uran 會把結果中的值換成名稱，但擋不住刻意外流。";
const item = (f: SecretFileView) => ({ label: `/secrets/${clean(f.name)}`, name: f.name, paused: f.paused === true });
const PAUSE: PauseText = {
  unit: "機密檔案",
  resume: [["之後", "Agent 立即又讀得到"]],
  pause: () => ({ facts: [["之後", "Agent 立即讀不到，執行中的也一樣"]], notes: ["已讀過它的程式仍保有內容。要完全停用，請到發行的網站撤銷。"] }),
};
const MASK_HELP = "勾選的值出現在 Agent 看到的結果時換成名稱，也不能 push 或寫進留言。\n一般的值 (例如 production) 不要勾，否則其他地方的同一個字也會換掉。";

interface Picked {
  data: string;
  label: string;
}

/** `file` 為 null：新增。`contentOnly`：設定跟著別台，這裡只能放內容 */
function FileDialog({ env, file, contentOnly, onClose, onSaved }: { env: EnvironmentView; file: SecretFileView | null; contentOnly: boolean; onClose: () => void; onSaved: (name: string, sent: Sent, gone: boolean) => void }) {
  const api = useHostApi();
  const [picked, setPicked] = useState<Picked | null>(null);
  /** 既有檔案目前的內容有哪些 key；讀到之前不能儲存，否則會清掉之前的勾選 */
  const [saved, setSaved] = useState<FileKeys | null>(null);
  const [found, setFound] = useState<FileKeys | null>(null);
  const [name, setName] = useState("");
  const [about, setAbout] = useState(file?.about ?? "");
  const [choice, setChoice] = useState<Choice>({});
  const [errors, setErrors] = useState<Partial<Record<"file" | "name" | "about", string>>>({});
  const [error, setError] = useState<string | null>(null);
  const picker = useRef<HTMLInputElement>(null);
  /** 使用者改過檔名後，換檔案不再改它 */
  const named = useRef(false);
  const targets = useTargets({ kind: "env_secret_file", environment: env.name, name: file?.name ?? "" });
  const to = usePicked(targets);
  const { busy, run } = useBusy();
  const left = useLeft();
  useEffect(() => left.leave, []);
  const inspect = (data: string | null) => api<FileKeys>("/api/environments/secret-files/inspect", { method: "POST", body: { environment: env.name, name: file?.name ?? null, data } });
  useEffect(() => {
    if (!file?.ready || contentOnly) return;
    const gone = left.mark();
    inspect(null).then(
      (k) => !gone() && setSaved(k),
      (e) => !gone() && setError(e instanceof ApiError ? e.message : "讀不到這個檔案"),
    );
  }, []);
  const drop = () => {
    setPicked(null);
    setFound(null);
  };
  useSecret(picked ? 1 : 0, drop, false);

  const pick = (f: File | undefined) => {
    if (!f) return;
    const bad = sizeError(f.size);
    setErrors((e) => ({ ...e, file: bad ?? undefined }));
    if (bad) return;
    void run(async () => {
      const gone = left.mark();
      setError(null);
      try {
        const data = base64(new Uint8Array(await f.arrayBuffer()));
        const keys = await inspect(data);
        if (gone()) return;
        setPicked({ data, label: `${clean(f.name)} (${formatBytes(f.size)})` });
        setFound(keys);
        if (!named.current) {
          setName(suggestName(f.name));
          setErrors((x) => ({ ...x, name: undefined }));
        }
      } catch (e) {
        if (!gone()) setErrors((x) => ({ ...x, file: e instanceof ApiError ? e.message : "讀不到這個檔案" }));
      }
    });
  };
  const shown = found ?? saved;
  const waiting = file !== null && file.ready && !contentOnly && !shown;
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const form = { name: name.trim(), about: about.trim(), picked: picked !== null };
    const bad = checkFile(form, env.secret_files, file);
    if (contentOnly && !picked) bad.file = "選一個檔案";
    else if (file && !picked && to.hosts.length > 0) bad.file = "要寫進其他主機，請選一個檔案";
    setErrors(bad);
    const first = (["file", "name", "about"] as const).find((k) => bad[k]);
    if (first) {
      e.currentTarget.querySelector<HTMLElement>(`[name="file_${first}"]`)?.focus();
      return;
    }
    void run(async () => {
      const gone = left.mark();
      setError(null);
      const target = file?.name ?? form.name;
      try {
        const body = { environment: env.name, name: target, about: form.about, data: picked?.data ?? null, ...choices(shown?.keys ?? [], choice), create: file === null };
        await api("/api/environments/secret-files/set", { method: "POST", body });
        const sent = await sendTo(
          to.hosts,
          (there) => there("/api/environments/secret-files/set", { method: "POST", body: { ...body, create: false } }),
          async (there) => (await there<EnvironmentView[]>("/api/environments")).some((e) => e.name === env.name && e.secret_files.some((f) => f.name === target)),
        );
        onSaved(target, sent, gone());
      } catch (e) {
        if (!gone()) setError(e instanceof ApiError ? e.message : "請求失敗");
      }
    });
  };
  const keys = contentOnly ? [] : (shown?.keys ?? []);
  return (
    <Dialog open title={file ? `修改 ${file.name}` : "新增機密檔案"} onClose={onClose}>
      <form aria-label="機密檔案" onSubmit={submit} noValidate>
        <div className="dialog-b">
          <Field label={file ? "新的檔案" : "檔案"} error={errors.file}>
            <span className="sf-pick">
              <Btn name="file_file" aria-label="選擇檔案" onClick={() => picker.current?.click()} disabled={busy}>
                選擇檔案
              </Btn>
              <span>{picked ? picked.label : file?.ready ? "不選表示不換" : ""}</span>
            </span>
          </Field>
          <input
            ref={picker}
            type="file"
            hidden
            onChange={(e) => {
              pick(e.target.files?.[0]);
              // 可以再選同一個檔案
              e.target.value = "";
            }}
          />
          {!file && (
            <Field label="檔名" error={errors.name} help="Agent 看到的檔名。" htmlFor="file-name">
              <input
                id="file-name"
                name="file_name"
                className="mono"
                value={name}
                maxLength={64}
                placeholder="app.env"
                aria-invalid={errors.name ? true : undefined}
                onChange={(e) => {
                  named.current = true;
                  setName(e.target.value);
                  setErrors((x) => ({ ...x, name: undefined }));
                }}
                spellCheck={false}
                autoCapitalize="none"
                autoComplete="off"
              />
            </Field>
          )}
          {!contentOnly && (
            <Field label="說明" error={errors.about} help="Agent 看得到，讓它知道用在哪裡、要放到哪個路徑。" htmlFor="file-about">
              <input id="file-about" name="file_about" value={about} maxLength={ABOUT_MAX * 2} placeholder="後端的設定，放在 api/.env" aria-invalid={errors.about ? true : undefined} onChange={(e) => setAbout(e.target.value)} autoComplete="off" />
            </Field>
          )}
          <ApplyTo targets={targets} picked={to.hosts} toggle={to.toggle} disabled={busy} />
          {keys.length > 0 && (
            <fieldset className="sf-keys">
              <legend className="field-l">
                要遮蔽的值 <InfoTip id="env-file-mask-help" text={MASK_HELP} label="要遮蔽的值的說明" />
              </legend>
              <div className="sf-list">
                {keys.map((k) => (
                  <label key={k.key} className="check">
                    <input type="checkbox" checked={isMasked(k, choice)} disabled={k.short} onChange={(e) => setChoice((c) => ({ ...c, [k.key]: e.target.checked }))} />
                    <Txt className="mono" value={k.key} />
                    {k.short && <span className="c-warn">太短，無法遮蔽</span>}
                  </label>
                ))}
              </div>
            </fieldset>
          )}
          {shown && shown.always > 0 && <p className="env-note">私鑰與 token 一定會遮蔽 ({shown.always} 個)</p>}
          {shown?.binary && <RiskNote headline="這不是文字檔：Agent 看到的結果不會遮蔽，只在 push 與交接檔案時比對。" />}
          {shown?.ssh_key && <RiskNote headline="這是 SSH 私鑰。改用這個環境的「SSH 登入」，Agent 不用讀到私鑰也能登入。" />}
          {shown?.connector && <RiskNote headline="有 GitLab 或 GitHub 的 token 時，Agent 可以直接呼叫 API，不經過 uran 的核准與秘密掃描。" />}
          <RiskNote tone="plain" headline="Agent 讀得到整份內容，處理不受信任的 MR、Issue 時也一樣。請用權限最小、可以撤銷的憑證。" />
          <InlineError error={error} />
        </div>
        <div className="dialog-f">
          <Btn type="submit" primary busy={busy} disabled={waiting}>
            {file ? "儲存" : "新增"}
          </Btn>
          <Btn onClick={onClose}>取消</Btn>
        </div>
      </form>
    </Dialog>
  );
}

export function EnvSecretFiles({ env, onReload }: { env: EnvironmentView; onReload: () => void }) {
  const api = useHostApi();
  /** 開啟的對話框：`new` 為新增 */
  const [editing, setEditing] = useState<SecretFileView | "new" | null>(null);
  const [removing, setRemoving] = useState<SecretFileView | null>(null);
  const act = useAction();
  const locked = useReadOnly();
  // 設定跟著別台：有哪些檔案由那台決定，內容在這裡放
  const own = useConfigurable() === "own";
  const where = useWhere();
  const listed = own && !locked ? `有哪些檔案 ${where}` : undefined;
  const sel = useSelection(useMemo(() => env.secret_files.map((x) => x.name), [env.secret_files]));
  const picked = env.secret_files.filter((x) => sel.selected.has(x.name));
  const pausing = usePausing({
    text: PAUSE,
    act,
    disabled: own,
    send: async (items: readonly ReturnType<typeof item>[], paused) => {
      await api("/api/environments/secret-files/pause", { method: "POST", body: { environment: env.name, names: items.map((x) => x.name), paused } });
      return [];
    },
    onDone: (ok) => {
      if (ok) sel.clear();
      onReload();
    },
  });
  const remove = (f: SecretFileView) =>
    void act.run(() => api("/api/environments/secret-files/unset", { method: "POST", body: { environment: env.name, name: f.name } }), `已移除 ${clean(f.name)}`).then(onReload);
  return (
    <section className="dsec" aria-label="機密檔案">
      <div className="env-ssh-h">
        <h2 className="ag-h">
          機密檔案 <InfoTip id="env-files-help" text={HELP} label="機密檔案的說明" /> <KeysThere />
        </h2>
        <div className="env-ssh-b">
          {picked.length > 0 && <PauseCmds buttons pausing={pausing} picked={picked.map(item)} />}
          <Btn onClick={() => setEditing("new")} disabled={act.busy || locked || own} title={listed}>
            新增檔案
          </Btn>
        </div>
      </div>
      {env.secret_files.length === 0 ? (
        <p className="env-note">沒有檔案</p>
      ) : (
        <div className="tablewrap">
          <table className="grid t-cards" aria-label="機密檔案">
            <thead>
              <tr>
                <th className="cb">
                  <input type="checkbox" aria-label="全選" checked={sel.all} disabled={act.busy || locked || own} onChange={sel.toggleAll} />
                </th>
                <th>路徑</th>
                <th>大小</th>
                <th>說明</th>
                <th>狀態</th>
                <th>
                  <span className="sr-only">操作</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {env.secret_files.map((f) => (
                <tr key={f.name} className={sel.selected.has(f.name) ? "picked" : undefined}>
                  <td className="cb">
                    <input type="checkbox" aria-label={`選取 ${clean(f.name)}`} disabled={act.busy || locked || own} checked={sel.selected.has(f.name)} onChange={() => sel.toggle(f.name)} />
                  </td>
                  <td data-label="路徑">
                    <Txt className="mono" value={`/secrets/${f.name}`} />
                  </td>
                  <td data-label="大小">{f.ready ? formatBytes(f.bytes) : "—"}</td>
                  <td className="ssh-fp t-full" data-label="說明">
                    {f.ready ? <Txt value={f.about} /> : <span className="c-warn">{own ? "還沒有內容，Agent 讀不到" : "讀不到檔案，這個環境的 Agent 無法開始：請重新選擇或移除"}</span>}
                  </td>
                  <td data-label="狀態">
                    <PauseState paused={f.paused === true} on="使用中" />
                    <LackedBy item={{ kind: "env_secret_file", environment: env.name, name: f.name }} to={`#/environments/${env.name}?section=secrets`} />
                  </td>
                  <td className="ssh-act t-full">
                    <PauseBtn pausing={pausing} item={item(f)} />
                    <Btn className="sm" aria-label={`修改 ${clean(f.name)}`} disabled={act.busy || locked} onClick={() => setEditing(f)}>
                      修改
                    </Btn>
                    <Btn className="sm danger" aria-label={`移除 ${clean(f.name)}`} disabled={act.busy || locked || own} title={listed} onClick={() => setRemoving(f)}>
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
        <FileDialog
          env={env}
          file={editing === "new" ? null : editing}
          contentOnly={own}
          onClose={() => setEditing(null)}
          onSaved={(name, sent, gone) => {
            // 等其他主機時已關掉：現在開著的是另一個
            if (!gone) setEditing(null);
            const { notice, error } = sentText(`已儲存 ${clean(name)}，Agent 現在就讀得到`, sent);
            act.setNotice(notice);
            act.setError(error);
            onReload();
          }}
        />
      )}
      <Confirm
        message={removing ? `移除 ${removing.name}？` : null}
        notes={["已讀過它的程式仍保有內容。要完全停用，請到發行的網站撤銷。"]}
        title="移除機密檔案"
        confirmLabel="移除"
        danger
        onCancel={() => setRemoving(null)}
        onConfirm={() => {
          const f = removing;
          setRemoving(null);
          if (f) remove(f);
        }}
      />
    </section>
  );
}
