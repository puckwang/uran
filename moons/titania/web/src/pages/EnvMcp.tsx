// 環境頁的「MCP Server」：新增、移除、登入的指令。哪些 Agent 能用在 Agent 頁勾選。

import { useHref, useHostApi } from "../lib/hosts";
import { useEffect, useState, type FormEvent } from "react";
import { ApiError } from "../api/client";
import type { EnvironmentView, McpServerView } from "../api/types";
import { Btn, Confirm, CopyButton, Dialog, Field, InfoTip, InlineError, MessageBar, RiskNote, SelectField, Txt } from "../components/ui";
import { checkMcp, EMPTY_MCP, MCP_URL_MAX, mcpHost, mcpLoginCommand, type McpForm } from "../lib/envMcp";
import { clean } from "../lib/text";
import { useAction, useBusy, useLeft } from "../lib/useApi";

const HELP = "讓 Agent 使用外部服務的 tool，例如 Sentry、Notion。\n新增後，到 Agent 頁的「Tool」勾選才能用。下一個回合生效。\n只支援 HTTPS 的遠端 Server。";
const LOGIN_HELP = "OAuth：新增後，在終端機執行顯示的指令登入。\nToken：先存成這個環境的「Agent 的 Secret」，再選它。uran 以 Authorization: Bearer 送出。";

function McpDialog({ env, onClose, onSaved }: { env: EnvironmentView; onClose: () => void; onSaved: (f: McpForm) => void }) {
  const api = useHostApi();
  const [form, setForm] = useState<McpForm>(EMPTY_MCP);
  const [errors, setErrors] = useState<Partial<Record<keyof McpForm, string>>>({});
  const [error, setError] = useState<string | null>(null);
  const { busy, run } = useBusy();
  const left = useLeft();
  useEffect(() => left.leave, []);
  const set = (k: keyof McpForm) => (v: string) => {
    setForm((f) => ({ ...f, [k]: v }));
    setErrors((e) => ({ ...e, [k]: undefined }));
  };
  const target = mcpHost(form.url.trim());
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = { ...form, name: form.name.trim(), url: form.url.trim() };
    const bad = checkMcp(f, env.mcp);
    setErrors(bad);
    const first = (["name", "url"] as const).find((k) => bad[k]);
    if (first) {
      e.currentTarget.querySelector<HTMLElement>(`[name="mcp_${first}"]`)?.focus();
      return;
    }
    void run(async () => {
      const gone = left.mark();
      setError(null);
      try {
        await api("/api/environments/mcp/add", { method: "POST", body: { environment: env.name, name: f.name, url: f.url, secret: f.secret || null } });
        onSaved(f);
      } catch (e) {
        if (!gone()) setError(e instanceof ApiError ? e.message : "請求失敗");
      }
    });
  };
  return (
    <Dialog open title="新增 MCP Server" onClose={onClose}>
      <form aria-label="MCP Server" onSubmit={submit} noValidate>
        <div className="dialog-b">
          <Field label="名稱" error={errors.name}>
            <input name="mcp_name" className="mono" value={form.name} maxLength={32} placeholder="sentry" aria-invalid={errors.name ? true : undefined} onChange={(e) => set("name")(e.target.value)} spellCheck={false} autoCapitalize="none" autoComplete="off" />
          </Field>
          <Field label="網址" error={errors.url}>
            <input name="mcp_url" type="url" className="mono" value={form.url} maxLength={MCP_URL_MAX} placeholder="https://mcp.sentry.dev/mcp" aria-invalid={errors.url ? true : undefined} onChange={(e) => set("url")(e.target.value)} spellCheck={false} autoCapitalize="none" autoComplete="off" />
          </Field>
          <SelectField
            name="mcp_secret"
            label="登入"
            value={form.secret}
            options={[{ value: "", label: "OAuth，或不用登入" }, ...env.secrets.map((s) => ({ value: s.name, label: `Token：${s.name}` }))]}
            onChange={set("secret")}
            help={LOGIN_HELP}
          />
          {form.secret === "" && <RiskNote tone="plain" headline="OAuth 的登入由所有環境共用：其他環境的 Agent 也讀得到。" />}
          {"host" in target && <RiskNote headline={`${env.name} 的所有 Agent 都能連到 ${target.host}，包括沒勾選這個 Server 的。`} />}
          <InlineError error={error} />
        </div>
        <div className="dialog-f">
          <Btn type="submit" primary busy={busy}>
            新增
          </Btn>
          <Btn onClick={onClose}>取消</Btn>
        </div>
      </form>
    </Dialog>
  );
}

function LoginCommand({ env, server }: { env: string; server: string }) {
  const cmd = mcpLoginCommand(env, server);
  return (
    <span className="mcp-cmd">
      <span className="dim">要登入時執行</span>
      <code className="mono">{cmd}</code>
      <CopyButton text={cmd} label="登入的指令" />
    </span>
  );
}

export function EnvMcp({ env, onReload }: { env: EnvironmentView; onReload: () => void }) {
  const api = useHostApi();
  const href = useHref();
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<McpServerView | null>(null);
  const act = useAction();
  const remove = (s: McpServerView) =>
    void act
      .run(() => api("/api/environments/mcp/remove", { method: "POST", body: { environment: env.name, name: s.name } }), `已移除 ${clean(s.name)}`)
      .then(onReload);
  return (
    <section id="env-sec-mcp" tabIndex={-1} className="dsec" aria-label="MCP Server">
      <div className="env-ssh-h">
        <h2 className="ag-h">
          MCP Server <InfoTip id="env-mcp-help" text={HELP} label="MCP Server 的說明" />
        </h2>
        <Btn onClick={() => setAdding(true)} disabled={act.busy}>
          新增 MCP Server
        </Btn>
      </div>
      {env.mcp.length === 0 ? (
        <p className="env-note">沒有 MCP Server</p>
      ) : (
        <div className="tablewrap">
          <table className="grid t-cards" aria-label="MCP Server">
            <thead>
              <tr>
                <th>名稱</th>
                <th>網址</th>
                <th>登入</th>
                <th>可用的 Agent</th>
                <th>
                  <span className="sr-only">操作</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {env.mcp.map((s) => (
                <tr key={s.name}>
                  <td data-label="名稱">
                    <Txt className="mono" value={s.name} />
                  </td>
                  <td className="ssh-fp t-full" data-label="網址">
                    <Txt className="mono" value={s.url} />
                  </td>
                  <td className="ssh-fp t-full" data-label="登入">
                    {s.secret ? <Txt className="mono" value={s.secret} /> : <LoginCommand env={env.name} server={s.name} />}
                  </td>
                  <td className="ssh-fp" data-label="可用的 Agent">
                    {s.agents.length === 0
                      ? env.agents.length === 0
                        ? "—"
                        : env.agents.slice(0, 1).map((a) => (
                            <a key={a} href={href({ page: "agent", name: a, section: "tools" })}>
                              去勾選
                            </a>
                          ))
                      : s.agents.map((a, i) => (
                          <span key={a}>
                            {i > 0 && "、"}
                            <a href={href({ page: "agent", name: a, section: "tools" })}>
                              <Txt value={a} />
                            </a>
                          </span>
                        ))}
                  </td>
                  <td className="ssh-act t-full">
                    <Btn className="sm danger" aria-label={`移除 ${clean(s.name)}`} disabled={act.busy} onClick={() => setRemoving(s)}>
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
      {adding && (
        <McpDialog
          env={env}
          onClose={() => setAdding(false)}
          onSaved={(f) => {
            setAdding(false);
            act.setNotice(f.secret ? `已新增 ${f.name}。到 Agent 頁勾選後才能用` : `已新增 ${f.name}。要登入時在終端機執行表中的指令，再到 Agent 頁勾選`);
            onReload();
          }}
        />
      )}
      <Confirm
        message={removing ? `移除 ${removing.name}？` : null}
        facts={removing && removing.agents.length > 0 ? [["影響", `${removing.agents.join("、")} 下一個回合起不能用它的 tool`]] : []}
        notes={[removing?.secret ? `${removing.secret} 仍留在「Agent 的 Secret」。` : "OAuth 的登入資料不會一起刪除。要完全停用，請到該服務的網站撤銷。"]}
        title="移除 MCP Server"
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
