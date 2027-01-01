// 設定的維護類分頁：私有 registry (docs/web/screens.md「設定」) 與 Agent 頁的負責的 Repository。

import { KeysScope, useConfigurable, useHostApi } from "../lib/hosts";
import { Fragment, useState } from "react";

import { UPSTREAM_ECOSYSTEMS, type UpstreamAuth, type UpstreamEcosystem, type UpstreamView } from "../api/types";
import { AddDialog, type AddAsk, type Errors } from "../components/AddDialog";
import { ApplyTo, LackedBy } from "../components/ApplyTo";
import { Icon } from "../components/Icon";
import { Select } from "../components/Select";
import { NpmTokenGuide } from "../components/TokenGuide";
import { Btn, Cmd, CmdBar, CmdSep, Confirm, Dot, Empty, Field, GridCount, InfoTip, LoadBar, MessageBar, Txt, type Fact } from "../components/ui";
import { sendTo, sentText, usePicked, useTargets, type Sent } from "../lib/applyTo";
import { clean } from "../lib/text";
import { AUTH_LABEL, authOptions, checkCredential, checkUpstreamForm, credentialHint, EMPTY_UPSTREAM, isPlainHttp, moveName, PUBLIC, publicShadowsPrivate, removeWidens, upstreamBody, upstreamsOf, type UpstreamForm } from "../lib/upkeep";
import { useAction, useApi } from "../lib/useApi";
import { useSecret } from "../lib/unsaved";

// ---- 私有 registry ----

const REGISTRY_HELP = "安裝套件時依序查詢，以第一個有該套件的為準。public 是公有 registry。\n新增的排在最前面，每分鐘最多 5 次。";
const AUTH_HELP = "憑證儲存後不會顯示。";

const HELP = {
  ecosystem: "只支援 npm 與 NuGet。",
  name: "小寫英數字開頭，只能用 a-z、0-9、-，最長 32 字元。不能用 public。\n憑證存成 Secret registry-<名稱>。",
  url: "只接受 https，不能含帳密與 query。要用 http 時勾「允許 http」。\nnpm：registry 的網址。NuGet：…/index.json。",
  auth: "無：不認證。Basic：帳號:密碼。Bearer：token。API key：X-NuGet-ApiKey 標頭，只限 NuGet。",
  ca: "選填。私有 CA 的 PEM 憑證，可以多張；設定後只信任它。不能含私鑰，最多 64 KiB。",
  redirect:
    "這個 registry 把套件轉到公有 registry 時，改查順序中的下一個。預設關閉，安裝會失敗。GitLab 的 package forwarding 會這樣轉。\n風險：私有套件被刪除或憑證失效時，會裝到別人在公有 registry 註冊的同名套件。\n只限同一個套件；白名單照舊。",
  http: "憑證與套件以明文傳送，可能被竊聽或竄改。預設關閉。",
};

const REDIRECT_LABEL = "轉向公有時查下一個";
const REDIRECT_RISK = "私有套件被刪除或憑證失效而轉向時，別人在公有 registry 註冊的同名套件會頂替它";

const ECO_LABEL: Record<UpstreamEcosystem, string> = { npm: "npm", nuget: "NuGet" };

/** 確認對話框：放寬的移除與順序 */
interface Ask {
  title: string;
  label: string;
  message: string;
  facts: readonly Fact[];
  danger: boolean;
  run: () => void;
}

function AskDialog({ ask, onClose }: { ask: Ask | null; onClose: () => void }) {
  return (
    <Confirm
      message={ask?.message ?? null}
      facts={ask?.facts ?? []}
      title={ask?.title ?? ""}
      confirmLabel={ask?.label ?? ""}
      danger={ask?.danger}
      onCancel={onClose}
      onConfirm={() => {
        onClose();
        ask?.run();
      }}
    />
  );
}

function Credential({ u }: { u: UpstreamView }) {
  if (u.auth === "none") return <span className="dim">無</span>;
  return (
    <span className="up-auth">
      {AUTH_LABEL[u.auth]}
      {u.credential_set ? <Dot tone="ok">憑證已設定</Dot> : <Dot tone="warn">憑證未設定</Dot>}
    </span>
  );
}

/** 把憑證寫進選的主機；剛新增的要等設定跟過去 */
const sendCredential = (hosts: readonly string[], { name, url, auth, ecosystem }: UpstreamView, credential: string) =>
  sendTo(
    hosts,
    (there) => there("/api/settings/upstreams/credential", { method: "POST", body: { name, url, credential } }),
    async (there) => (await there<UpstreamView[]>("/api/settings/upstreams")).some((u) => u.name === name && u.url === url && u.auth === auth && u.ecosystem === ecosystem),
  );

/** 換一個 registry 的憑證 */
function CredentialDialog({ u, onClose, onSaved }: { u: UpstreamView; onClose: () => void; onSaved: (sent: Sent) => void }) {
  const api = useHostApi();
  const [value, setValue] = useState("");
  const [errors, setErrors] = useState<Errors>({});
  const targets = useTargets({ kind: "registry", name: `registry-${u.name}` });
  const to = usePicked(targets);
  const hint = credentialHint(u.ecosystem, u.auth);
  useSecret(value === "" ? 0 : 1, () => setValue(""), false);
  return (
    <AddDialog
      open
      title={`${clean(u.name)} 的憑證`}
      submitLabel="儲存"
      onClose={onClose}
      errors={errors}
      setErrors={setErrors}
      validate={() => ({ credential: checkCredential(u.auth, value) })}
      send={async () => {
        await api("/api/settings/upstreams/credential", { method: "POST", body: { name: u.name, url: u.url, credential: value } });
        onSaved(await sendCredential(to.hosts, u, value));
      }}
    >
      <Field label="新的憑證" error={errors.credential} help={`${hint.help}\n${AUTH_HELP}`} htmlFor="up-new-credential">
        <input id="up-new-credential" name="credential" type="password" className="mono" value={value} placeholder={hint.placeholder} onChange={(e) => setValue(e.target.value)} autoComplete="new-password" spellCheck={false} autoCapitalize="none" />
      </Field>
      {u.ecosystem === "npm" && u.auth === "bearer" && <NpmTokenGuide />}
      <ApplyTo targets={targets} picked={to.hosts} toggle={to.toggle} />
    </AddDialog>
  );
}

export function Registries() {
  const api = useHostApi();
  const { data, error, initial, refreshing, reload } = useApi<UpstreamView[]>("/api/settings/upstreams");
  const act = useAction();
  /** 正在換憑證的 */
  const [keying, setKeying] = useState<UpstreamView | null>(null);
  const noKeys = useConfigurable() === "none";
  const [adding, setAdding] = useState(false);
  const [form, setForm] = useState<UpstreamForm>(EMPTY_UPSTREAM);
  const hint = credentialHint(form.ecosystem, form.auth);
  const targets = useTargets({ kind: "registry", name: `registry-${form.name}` });
  const to = usePicked(targets);
  const saved = (text: string, sent: Sent) => {
    const { notice, error } = sentText(text, sent);
    act.setNotice(notice);
    act.setError(error);
    reload();
  };
  const [errors, setErrors] = useState<Errors>({});
  const [ask, setAsk] = useState<Ask | null>(null);
  // session 到期時立即清掉憑證 (不留在隱藏的頁面)
  useSecret(form.credential === "" ? 0 : 1, () => setForm((f) => ({ ...f, credential: "" })), false);
  const list = data ?? [];
  const set = <K extends keyof UpstreamForm>(k: K, v: UpstreamForm[K]) => setForm((f) => ({ ...f, [k]: v }));

  const close = () => {
    setAdding(false);
    // 憑證不留在記憶體
    setForm(EMPTY_UPSTREAM);
    to.clear();
    setErrors({});
  };

  const namesOf = (eco: UpstreamEcosystem) => upstreamsOf(list, eco).map((u) => u.name);

  const order = (eco: UpstreamEcosystem, names: string[]) => void act.run(() => api("/api/settings/upstreams/order", { method: "POST", body: { ecosystem: eco, names } }), "已調整順序").then(reload);

  const move = (eco: UpstreamEcosystem, i: number, delta: -1 | 1) => {
    const next = moveName(namesOf(eco), i, delta);
    if (!next) return;
    if (!publicShadowsPrivate(next)) return order(eco, next);
    setAsk({
      title: "公有 registry 排到私有之前",
      label: "確認調整順序",
      message: `${ECO_LABEL[eco]} 會先查公有 registry，再查私有 registry。`,
      facts: [
        ["順序", <span className="mono">{next.map(clean).join(" → ")}</span>],
        ["風險", "別人可在公有 registry 註冊與私有套件同名的套件，Portia 會先取得它"],
      ],
      danger: true,
      run: () => order(eco, next),
    });
  };

  const remove = (u: UpstreamView) => {
    const name = clean(u.name);
    const widens = removeWidens(namesOf(u.ecosystem), u.name);
    const facts: Fact[] =
      u.name === PUBLIC
        ? [["之後", "不再從公有 registry 取得套件"]]
        : [
            ["之後", widens ? "它的套件名稱改由公有 registry 解析" : "它的套件改由其他私有 registry 解析"],
            ...(u.secret ? [["憑證", `一併刪除 Secret ${clean(u.secret)}`] as Fact] : []),
          ];
    setAsk({
      title: "移除 registry",
      label: "確認移除",
      message: `移除 ${ECO_LABEL[u.ecosystem]} 的 ${name}？`,
      facts,
      danger: widens,
      run: () => void act.run(() => api("/api/settings/upstreams/remove", { method: "POST", body: { ecosystem: u.ecosystem, name: u.name } }), `已移除 ${name}`).then(reload),
    });
  };

  const redirect = (u: UpstreamView, next: boolean) => {
    const name = clean(u.name);
    const send = () =>
      void act
        .run(() => api("/api/settings/upstreams/redirect", { method: "POST", body: { ecosystem: u.ecosystem, name: u.name, public_redirect: next ? "next" : "deny" } }), `已儲存 ${name} 的選項`)
        .then(reload);
    if (!next) return send();
    setAsk({
      title: "轉向公有 registry 時查下一個",
      label: "確認開啟",
      message: `${ECO_LABEL[u.ecosystem]} 的 ${name} 把套件轉向公有 registry 時，視為沒有這個套件？`,
      facts: [
        ["之後", "Portia 改查順序中的下一個 registry，不再讓安裝失敗"],
        ["風險", REDIRECT_RISK],
      ],
      danger: true,
      run: send,
    });
  };

  const addAsk = (): AddAsk => {
    const plain = isPlainHttp(form);
    return {
      message: `新增 ${ECO_LABEL[form.ecosystem]} 的私有 registry ${form.name}？`,
      facts: [
        ["連線", <>Portia 會連到 <span className="mono">{form.url}</span></>],
        ["順序", `排在 ${ECO_LABEL[form.ecosystem]} 的公有 registry 與其他 registry 之前`],
        ["傳送", plain ? "http 明文：憑證與套件內容可被竊聽或竄改" : "https"],
        ["憑證", form.auth === "none" ? "無" : `存成 Secret registry-${form.name}，之後不顯示`],
        ...(form.redirectNext ? [["轉向公有", `改查下一個 registry。${REDIRECT_RISK}`] as Fact] : []),
      ],
      danger: plain || form.redirectNext,
    };
  };

  const btn = (label: string, icon: "up" | "down", disabled: boolean, onClick: () => void) => (
    <Btn className="sm" aria-label={label} title={label} paused={act.busy} disabled={disabled} onClick={onClick}>
      <Icon name={icon} size={14} />
    </Btn>
  );

  return (
    <>
      <CmdBar>
        <Cmd icon="add" label="新增" onClick={() => setAdding(true)} />
        <CmdSep />
        <Cmd icon="refresh" label="重新整理" onClick={reload} busy={refreshing} />
      </CmdBar>
      <MessageBar error={act.error ?? (data && error)} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <LoadBar on={refreshing && !initial} />
      <div className="tablewrap">
        <table className="grid up-t">
          <thead>
            <tr>
              <th className="num">順序</th>
              <th>
                名稱 <InfoTip id="up-help" text={REGISTRY_HELP} label="私有 registry 的說明" />
              </th>
              <th>網址</th>
              <th>
                認證 <InfoTip id="up-auth-help" text={AUTH_HELP} label="憑證的說明" />
              </th>
              <th>
                選項 <InfoTip id="up-redirect-help" text={`${REDIRECT_LABEL}：${HELP.redirect}`} label="選項的說明" />
              </th>
              <th className="up-acts-h">操作</th>
            </tr>
          </thead>
          <tbody>
            {list.length === 0 && <Empty cols={6} loading={initial} error={data === null ? error : null} onRetry={reload} />}
            {UPSTREAM_ECOSYSTEMS.map((eco) => {
              const rows = upstreamsOf(list, eco);
              return (
                <Fragment key={eco}>
                  {/* 依生態系分組：順序只在組內 */}
                  {rows.length > 0 && (
                    <tr className="au-day up-g">
                      <th colSpan={6} scope="colgroup">
                        {ECO_LABEL[eco]}
                      </th>
                    </tr>
                  )}
                  {rows.map((u, i) => {
                    const name = `${ECO_LABEL[eco]} 的 ${clean(u.name)}`;
                    return (
                      <tr key={`${eco}:${u.name}`}>
                        <td className="num">{u.position}</td>
                        <td className="mono up-name">
                          <Txt value={u.name} />
                          {u.name === PUBLIC && <span className="tag up-tag">公有</span>}
                        </td>
                        <td className="mono up-url" title={clean(u.url)}>
                          <Txt value={u.url} />
                        </td>
                        <td className="up-cred">
                          <Credential u={u} />
                          {u.secret && <LackedBy item={{ kind: "registry", name: u.secret }} to="#/settings/registries" />}
                        </td>
                        <td className="up-opts">
                          {u.ca && <span className="tag up-tag">私有 CA</span>}
                          {u.allow_http && <span className="tag warn up-tag">http</span>}
                          {u.name !== PUBLIC && (
                            <label className="check up-redirect">
                              <input type="checkbox" aria-label={`${name} ${REDIRECT_LABEL}`} checked={u.public_redirect === "next"} disabled={act.busy} onChange={(e) => redirect(u, e.target.checked)} />
                              {REDIRECT_LABEL}
                            </label>
                          )}
                        </td>
                        <td className="up-act">
                          <span className="up-acts">
                            {btn(`上移 ${name}`, "up", u.default || i === 0, () => move(eco, i, -1))}
                            {btn(`下移 ${name}`, "down", u.default || i === rows.length - 1, () => move(eco, i, 1))}
                            {u.auth !== "none" && (
                              <button type="button" className="btn sm" aria-label={`更換 ${name} 的憑證`} disabled={noKeys || act.busy} onClick={() => setKeying(u)}>
                                換憑證
                              </button>
                            )}
                            <button type="button" className="btn sm" aria-label={`移除 ${name}`} disabled={u.default || act.busy} onClick={() => remove(u)}>
                              移除
                            </button>
                          </span>
                        </td>
                      </tr>
                    );
                  })}
                </Fragment>
              );
            })}
          </tbody>
        </table>
      </div>
      <GridCount n={list.length} />
      <AskDialog ask={ask} onClose={() => setAsk(null)} />
      {keying && (
        <KeysScope>
          <CredentialDialog u={keying} onClose={() => setKeying(null)} onSaved={(sent) => saved(`已更換 ${clean(keying.name)} 的憑證`, sent)} />
        </KeysScope>
      )}
      <AddDialog
        open={adding}
        title="新增私有 registry"
        large
        onClose={close}
        errors={errors}
        setErrors={setErrors}
        validate={() => checkUpstreamForm(form)}
        wide={addAsk}
        confirmTitle="確認新增 registry"
        send={async () => {
          await api("/api/settings/upstreams", { method: "POST", body: upstreamBody(form) });
          // 網址以存好的為準 (core 會補上結尾的 /)
          const added = to.hosts.length === 0 || form.auth === "none" ? undefined : (await api<UpstreamView[]>("/api/settings/upstreams")).find((u) => u.name === form.name);
          saved(`已新增 ${form.name}`, added ? await sendCredential(to.hosts, added, form.credential) : { ok: [], failed: [] });
        }}
      >
        <Field label="生態系" error={errors.ecosystem} help={HELP.ecosystem}>
          <Select
            name="ecosystem"
            label="生態系"
            value={form.ecosystem}
            options={UPSTREAM_ECOSYSTEMS.map((e) => ({ value: e, label: ECO_LABEL[e] }))}
            onChange={(e) => setForm((f) => ({ ...f, ecosystem: e, auth: authOptions(e).includes(f.auth) ? f.auth : "none" }))}
          />
        </Field>
        <Field label="名稱" error={errors.name} help={HELP.name} htmlFor="up-name">
          <input id="up-name" name="name" className="mono" value={form.name} maxLength={32} onChange={(e) => set("name", e.target.value)} spellCheck={false} autoCapitalize="none" autoComplete="off" />
        </Field>
        <Field label="網址" error={errors.url} help={HELP.url} htmlFor="up-url">
          <input
            id="up-url"
            name="url"
            className="mono"
            value={form.url}
            onChange={(e) => set("url", e.target.value)}
            placeholder={form.ecosystem === "nuget" ? "https://nexus.example.internal/repository/nuget/index.json" : "https://nexus.example.internal/repository/npm/"}
            spellCheck={false}
            autoCapitalize="none"
            autoComplete="off"
          />
        </Field>
        <Field label="認證" error={errors.auth} help={HELP.auth}>
          <Select<UpstreamAuth> name="auth" label="認證" value={form.auth} options={authOptions(form.ecosystem).map((a) => ({ value: a, label: AUTH_LABEL[a] }))} onChange={(a) => setForm((f) => ({ ...f, auth: a, credential: "" }))} />
        </Field>
        {form.auth !== "none" && (
          <Field label="憑證" error={errors.credential} help={`${hint.help}\n${AUTH_HELP}`} htmlFor="up-credential">
            <input id="up-credential" name="credential" type="password" className="mono" value={form.credential} placeholder={hint.placeholder} onChange={(e) => set("credential", e.target.value)} autoComplete="new-password" spellCheck={false} autoCapitalize="none" />
          </Field>
        )}
        {form.ecosystem === "npm" && form.auth === "bearer" && <NpmTokenGuide />}
        {form.auth !== "none" && <ApplyTo targets={targets} picked={to.hosts} toggle={to.toggle} />}
        <Field label="CA" error={errors.ca} help={HELP.ca} htmlFor="up-ca">
          <textarea id="up-ca" name="ca" className="mono" rows={4} value={form.ca} onChange={(e) => set("ca", e.target.value)} placeholder="-----BEGIN CERTIFICATE-----" spellCheck={false} autoCapitalize="none" autoComplete="off" />
        </Field>
        <div className="up-http">
          <label className="check">
            <input type="checkbox" name="allow_http" checked={form.allowHttp} onChange={(e) => set("allowHttp", e.target.checked)} />
            允許 http
          </label>
          <InfoTip id="up-http-help" text={HELP.http} label="允許 http 的說明" />
          {form.allowHttp && (
            <span className="tag warn" role="note">
              憑證以明文傳送
            </span>
          )}
        </div>
        <div className="up-http">
          <label className="check">
            <input type="checkbox" name="public_redirect" checked={form.redirectNext} onChange={(e) => set("redirectNext", e.target.checked)} />
            {REDIRECT_LABEL}
          </label>
          <InfoTip id="up-redirect-add-help" text={HELP.redirect} label={`${REDIRECT_LABEL}的說明`} />
        </div>
      </AddDialog>
    </>
  );
}

// ---- Repo ----
