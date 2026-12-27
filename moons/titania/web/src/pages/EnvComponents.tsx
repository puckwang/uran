// 環境頁的「環境元件」：勾選 Node.js、Python、Rust、.NET、Playwright 的版本。在背景安裝，完成後執行中的 session 直接可用

import { useHostApi } from "../lib/hosts";
import { useState } from "react";

import type { EnvironmentView, EnvComponentsSet, ComponentList } from "../api/types";
import { Icon } from "../components/Icon";
import { Btn, Confirm, type Fact, InfoTip, MessageBar, Txt } from "../components/ui";
import { kindLabel, kindOf, makeDefault, MAX_COMPONENTS, quickVersions, sameComponents, COMPONENT_KINDS, toggleComponent, type ComponentKind, componentLabel, versionError, versionOf } from "../lib/envComponents";
import { errorText } from "../lib/coreText";
import { clean } from "../lib/text";
import { useAction } from "../lib/useApi";

const HELP =
  "為 Agent 裝指定版本的語言與瀏覽器，取自官方的 container image。不必重建 image，執行中的 session 直接可用。\n有多個版本時，依 repo 的 .nvmrc、.python-version、rust-toolchain.toml、global.json 選，沒有時用預設版本；.NET 用最新的。\nPlaywright 要與專案的 playwright 套件同版本；1 是最新版。\nAgent 也能用 request_component 申請。";

const list = (components: readonly string[]) => (components.length === 0 ? "—" : components.map(componentLabel).join("、"));

function KindRow({ kind, label, example, draft, saved, disabled, outdated, onChange }: { kind: ComponentKind; label: string; example: string; draft: string[]; saved: EnvironmentView["components"]; disabled: boolean; outdated: readonly string[]; onChange: (t: string[]) => void }) {
  const api = useHostApi();
  const [quick, setQuick] = useState<string[] | null>(null);
  const [other, setOther] = useState("");
  const [bad, setBad] = useState<string | null>(null);
  const act = useAction();
  const mine = draft.filter((t) => kindOf(t) === kind);
  const full = draft.length >= MAX_COMPONENTS;
  const load = () =>
    void act.run(async () => {
      const r = await api<ComponentList>("/api/environments/components/versions", { method: "POST", body: { kind } });
      setQuick(quickVersions(kind, r.items));
    });
  const add = () => {
    const v = other.trim();
    const why = versionError(draft, kind, v);
    setBad(why);
    if (why) return;
    onChange([...draft, `${kind}@${v}`]);
    setOther("");
  };
  // 已在清單的也列出來，才能取消勾選
  const options = [...new Set([...mine, ...(quick ?? []).map((v) => `${kind}@${v}`)])];
  return (
    <fieldset className="et-kind" disabled={disabled}>
      <legend>{label}</legend>
      <div className="et-opts">
        {options.map((t) => {
          const on = mine.includes(t);
          const now = saved.find((s) => s.component === t);
          return (
            <span key={t} className="et-opt">
              <label>
                <input type="checkbox" checked={on} disabled={!on && full} onChange={() => onChange(toggleComponent(draft, t))} aria-label={componentLabel(t)} />
                <span className="mono">{versionOf(t)}</span>
              </label>
              {now?.version && now.version !== versionOf(t) && <span className="dim mono">({clean(now.version)})</span>}
              {on && now && !now.version && <span className="chip warn">未安裝</span>}
              {outdated.includes(t) && <span className="chip run">有更新</span>}
              {on && mine.length > 1 && kind !== "dotnet" && (mine[0] === t ? <span className="chip">預設</span> : (
                <button type="button" className="linkbtn" onClick={() => onChange(makeDefault(draft, t))} aria-label={`把 ${componentLabel(t)} 設為預設`}>
                  設為預設
                </button>
              ))}
            </span>
          );
        })}
        {options.length === 0 && <span className="dim">{kind === "node" || kind === "python" ? "用 image 內建的版本" : "未安裝"}</span>}
        {quick === null && (
          <Btn busy={act.busy} onClick={load} aria-label={`列出 ${label} 的版本`}>
            列出版本
          </Btn>
        )}
        <span className="et-other">
          <input name={`component_${kind}`} className="mono" aria-label={`${label} 的其他版本`} aria-invalid={bad !== null} placeholder={example} value={other} maxLength={17} spellCheck={false} autoCapitalize="none" autoComplete="off"
            onChange={(e) => {
              setOther(e.target.value);
              setBad(null);
            }}
            onKeyDown={(e) => {
              if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
              e.preventDefault();
              add();
            }}
          />
          <Btn onClick={add} disabled={other.trim() === ""} aria-label={`加入 ${label} 的版本`}>
            加入
          </Btn>
        </span>
      </div>
      {bad && <p className="field-e" role="alert">{bad}</p>}
      <MessageBar error={act.error} onClose={() => act.setError(null)} />
    </fieldset>
  );
}

export function EnvComponents({ env, onReload }: { env: EnvironmentView; onReload: () => void }) {
  const api = useHostApi();
  const saved = env.components.map((t) => t.component);
  /** 修改中的清單；沒有修改時跟著伺服器 */
  const [edit, setEdit] = useState<{ from: string[]; components: string[] } | null>(null);
  const [crates, setCrates] = useState(false);
  const [recent, setRecent] = useState(false);
  const [asking, setAsking] = useState<"save" | "update" | null>(null);
  const [outdated, setOutdated] = useState<string[]>([]);
  const act = useAction();
  const job = env.components_job;
  const running = job !== null && job.error === null;
  const draft = edit?.components ?? saved;
  const hasRust = draft.some((t) => kindOf(t) === "rust");
  const openCrates = hasRust && !env.crates_io && crates;
  const dirty = !sameComponents(draft, saved) || openCrates;
  const moved = edit !== null && !sameComponents(edit.from, saved);
  const change = (components: string[]) => setEdit(sameComponents(components, saved) ? null : { from: edit?.from ?? saved, components });
  const missing = env.components.some((t) => t.version === null);
  const reset = () => {
    setEdit(null);
    setCrates(false);
    setRecent(false);
  };
  const send = (update: boolean) => {
    setAsking(null);
    const body: EnvComponentsSet = { name: env.name, from: edit?.from ?? saved, components: update ? saved : draft, update, crates_io: !update && openCrates, allow_recent: recent };
    void act
      .run(() => api("/api/environments/components/save", { method: "POST", body }), "開始安裝；完成後會顯示在這裡")
      .then((ok) => {
        if (!ok) return;
        reset();
        setOutdated([]);
        onReload();
      });
  };
  const check = () =>
    void act.run(async () => {
      const r = await api<ComponentList>("/api/environments/components/check", { method: "POST", body: { name: env.name } });
      setOutdated(r.items);
      act.setNotice(r.items.length === 0 ? "都是最新的" : null);
    });
  const added = draft.filter((t) => !saved.includes(t));
  const removed = saved.filter((t) => !draft.includes(t));
  const facts: Fact[] =
    asking === "update"
      ? [
          ["更新", list(outdated.length > 0 ? outdated : saved)],
          ["影響", "其他環境中相同的版本一起更新；用舊版本建立的 Python venv 可能要重建"],
        ]
      : [
          ...(added.length > 0 ? [["安裝", list(added)] as Fact] : []),
          ...(removed.length > 0 ? [["移除", list(removed)] as Fact] : []),
          ...(openCrates ? [["開放網域", "index.crates.io、static.crates.io (不經 Portia 的檢查)"] as Fact] : []),
          ["來源", "Docker Hub 與 mcr.microsoft.com 的官方 image"],
        ];
  if (recent) facts.push(["放行", "建立未滿 3 天的官方 image"]);
  return (
    <section id="env-sec-components" tabIndex={-1} className="dsec et" aria-label="環境元件">
      <h2 className="ag-h">
        環境元件 <InfoTip id="env-components-help" text={HELP} label="環境元件的說明" />
      </h2>
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      {running && (
        <p className="hint" role="status">
          <Icon name="refresh" size={14} />
          <span>安裝中：{list(job.components)}。需要幾分鐘，可以離開這一頁。</span>
        </p>
      )}
      {job?.error && (
        <p className="hint warn" role="alert">
          <Icon name="alert" size={14} />
          <span>
            沒有安裝 {list(job.components)}：<Txt value={errorText(job.error) ?? job.error} />
          </span>
        </p>
      )}
      {COMPONENT_KINDS.map((k) => (
        <KindRow key={k.kind} {...k} draft={draft} saved={env.components} disabled={running} outdated={outdated} onChange={change} />
      ))}
      {hasRust && !env.crates_io && (
        <label className="et-check">
          <input type="checkbox" name="crates_io" checked={crates} disabled={running} onChange={(e) => setCrates(e.target.checked)} />
          <span>允許連線 crates.io (Portia 不支援 Cargo，沒有開放時不能下載 crate)</span>
        </label>
      )}
      {(dirty || outdated.length > 0 || missing) && (
        <label className="et-check">
          <input type="checkbox" name="allow_recent" checked={recent} disabled={running} onChange={(e) => setRecent(e.target.checked)} />
          <span>放行建立未滿 3 天的官方 image (預設拒絕：等有問題的版本被發現)</span>
        </label>
      )}
      {moved && <p className="hint warn"><Icon name="info" size={14} /><span>清單已在別處改變，請先放棄修改再重新勾選。</span></p>}
      <div className={dirty ? "ag-actions ag-save dirty" : "ag-actions"}>
        {dirty && <span className="c-warn ag-dirty">有未儲存的變更</span>}
        <span className="sp" />
        {saved.length > 0 && !dirty && (
          <>
            <Btn busy={act.busy} disabled={running} onClick={check}>
              檢查更新
            </Btn>
            {(outdated.length > 0 || missing) && (
              <Btn disabled={running || act.busy} onClick={() => setAsking("update")}>
                {outdated.length > 0 ? "更新" : "重新安裝"}
              </Btn>
            )}
          </>
        )}
        {edit !== null && <Btn onClick={reset}>放棄修改</Btn>}
        <Btn primary busy={act.busy} disabled={!dirty || running || moved} onClick={() => setAsking("save")}>
          套用環境元件
        </Btn>
      </div>
      <Confirm
        message={asking === null ? null : asking === "update" ? `更新 ${clean(env.name)} 的環境元件？` : `變更 ${clean(env.name)} 的環境元件？這個環境的所有 Agent 都會使用。`}
        facts={facts}
        title="環境元件"
        confirmLabel={asking === "update" ? "更新" : added.length > 0 ? "安裝" : "套用"}
        danger={openCrates || recent}
        onCancel={() => setAsking(null)}
        onConfirm={() => send(asking === "update")}
      />
    </section>
  );
}

/** 環境卡片的摘要 */
export const componentsSummary = (e: EnvironmentView): string => (e.components.length === 0 ? "image 內建" : e.components.map((t) => `${kindLabel(kindOf(t.component))} ${versionOf(t.component)}`).join("、"));
