// 流程頁 (#/flows，docs/web/flows.md)：左側是流程與最近的執行，右側是畫布 (修改流程，或看一次執行)。

import { HostPick } from "../components/HostBar";
import { farOptions } from "../lib/coordinate";
import { useGo, useHostApi, useHref, useRemotes } from "../lib/hosts";
import { useEffect, useRef, useState } from "react";
import type { AgentView, FlowDef, FlowList, FlowRunDetail, FlowVersion, FlowView } from "../api/types";
import { AddDialog, type Errors } from "../components/AddDialog";
import { FlowCanvas, FlowThumb, type Picked } from "../components/FlowCanvas";
import { EdgeEditor, FlowSettings, Jump, NodeEditor, StepHistory, Versions, type RunAct } from "../components/FlowPanel";
import { Icon } from "../components/Icon";
import { Waiting } from "../components/Orbit";
import { POLL } from "../components/OverviewContext";
import { Splitter } from "../components/Splitter";
import { Btn, Cmd, CmdBar, Confirm, Dot, Dropdown, Field, LoadFailed, MessageBar, Txt } from "../components/ui";
import { addNode, checkBody, checkFlow, checkLabel, connect, defBody, lastStep, MAX_NODES, MAX_TEXT, needsYou, runState, template, TEMPLATES, waiting, type Template } from "../lib/flows";
import { shortTime } from "../lib/format";
import { flowPanelWidth } from "../lib/prefs";
import { useUrlFilter } from "../lib/urlFilter";
import { FLOW_STATUSES, type FlowOpen, type FlowStatus } from "../lib/router";
import { clean } from "../lib/text";
import { discardUnsaved, useUnsaved } from "../lib/unsaved";
import { useAction, useApi } from "../lib/useApi";
import { nfc } from "../lib/validate";
import { useNarrow } from "../lib/viewport";

const panelRoom = (work: HTMLElement) => Math.floor(work.clientWidth / 2);
/** 流程圖與右側面板之間 (窄時上下排列，不顯示) */
const PanelSplitter = () => <Splitter store={flowPanelWidth} name="--fl-panel-w" grow={-1} room={panelRoom} label="面板的寬度" />;

/** 執行超過這麼多筆才顯示狀態的篩選 */
const RUN_FILTER_FROM = 5;

/** `from`：這次的網址 (lib/urlFilter) */
export function Flows({ open, status: urlStatus, from }: { open: FlowOpen | null; status?: FlowStatus; from?: object }) {
  const href = useHref();
  const go = useGo();
  const list = useApi<FlowList>("/api/flows", { ...POLL, keep: true });
  const agents = useApi<AgentView[]>("/api/agents", POLL).data;
  const far = farOptions(useRemotes<AgentView[]>("/api/agents"));
  const own = (agents ?? []).map((a) => a.name);
  const names = [...own, ...far];
  const narrow = useNarrow();
  const same = (o: FlowOpen) => open !== null && open.kind === o.kind && ("id" in open ? open.id : 0) === ("id" in o ? o.id : 0);
  const now = Date.now();
  const flows = list.data?.flows ?? [];
  const every = list.data?.runs ?? [];
  const [{ status }, set] = useUrlFilter<{ status?: FlowStatus }>(from, { status: urlStatus }, (f) => href({ page: "flows", open, status: f.status }));
  const runs = status === undefined ? every : every.filter((r) => r.status === status);
  const states = FLOW_STATUSES.filter((x) => x === status || every.some((r) => r.status === x));
  return (
    <div className="page fl-page">
      <div className="title">
        {narrow && open !== null && (
          <a className="btn sm" href={href({ page: "flows", open: null, status })} aria-label="回到清單">
            <Icon name="left" />
          </a>
        )}
        <h1>流程</h1>
        <HostPick at="title" />
        <span className="sp" />
        {!(narrow && open !== null) && (
          <Btn primary onClick={() => go({ page: "flows", open: { kind: "new" } })}>
            <Icon name="add" />
            新增流程
          </Btn>
        )}
      </div>
      <div className="fl-cols">
        {!(narrow && open !== null) && (
          <nav className="fl-list" aria-label="流程與執行">
            {list.data === null && (list.error !== null ? <LoadFailed error={list.error} onRetry={list.reload} /> : <Waiting text="讀取流程中" small />)}
            {flows.map((f) => (
              <a key={f.id} href={href({ page: "flows", open: { kind: "flow", id: f.id }, status })} aria-current={same({ kind: "flow", id: f.id }) ? "page" : undefined}>
                <Txt value={f.name} />
                <span className="dim">{f.steps} 步</span>
              </a>
            ))}
            {list.data !== null && flows.length === 0 && <p className="dim">還沒有流程</p>}
            {every.length > 0 && <h2>執行</h2>}
            {(every.length > RUN_FILTER_FROM || status !== undefined) && (
              <Dropdown label="狀態" value={status ?? ""} options={[{ value: "" as const, label: "全部" }, ...states.map((x) => ({ value: x, label: runState(x).label }))]} onChange={(v) => set({ status: v === "" ? undefined : v })} />
            )}
            {every.length > 0 && runs.length === 0 && <p className="dim">沒有符合的執行</p>}
            {runs.map((r) => (
              <a key={`run-${r.id}`} href={href({ page: "flows", open: { kind: "run", id: r.id }, status })} aria-current={same({ kind: "run", id: r.id }) ? "page" : undefined}>
                <Txt value={r.text} />
                <span className="fl-sub">
                  <Dot tone={runState(r.status).tone}>{runState(r.status).label}</Dot>
                  <span className="dim">
                    {clean(r.name)} · {shortTime(r.updated_ms, now)}
                  </span>
                </span>
              </a>
            ))}
          </nav>
        )}
        {open?.kind === "new" && <NewFlow agents={agents === null ? null : own} far={far} onSaved={list.reload} />}
        {open?.kind === "flow" && <Saved key={open.id} id={open.id} agents={names} onChanged={list.reload} />}
        {open?.kind === "run" && <Run key={open.id} id={open.id} agents={names} />}
      </div>
    </div>
  );
}

// ---------------------------------------------------------------- 新增與修改

function NewFlow({ agents, far, onSaved }: { /** null：還沒讀到；範本只用這台的 */ agents: string[] | null; far: string[]; onSaved: () => void }) {
  const href = useHref();
  const [from, setFrom] = useState<Template | null>(null);
  if (from === null || agents === null) {
    return (
      <div className="fl-main">
        <div className="fl-bar">
          <h2>選一個範本</h2>
        </div>
        {agents === null ? (
          <Waiting text="讀取範本中" />
        ) : agents.length === 0 ? (
          <div className="empty">
            沒有設定好的 Agent
            <span className="empty-act">
              <a className="btn" href={href({ page: "agents" })}>
                <Icon name="add" />
                新增 Agent
              </a>
            </span>
          </div>
        ) : (
          <div className="cards">
            {TEMPLATES.map((t) => (
              <button key={t.key} type="button" className="acard fl-tpl" onClick={() => setFrom(t.key)}>
                <FlowThumb def={template(t.key, agents)} />
                <strong>{t.name}</strong>
                <span className="dim">{t.about}</span>
              </button>
            ))}
          </div>
        )}
      </div>
    );
  }
  const def = template(from, agents);
  return <Editor from={{ id: null, rev: null, name: from === "blank" ? "" : TEMPLATES.find((t) => t.key === from)!.name, def }} agents={[...agents, ...far]} onSaved={onSaved} />;
}

function Saved({ id, agents, onChanged }: { id: number; agents: string[]; onChanged: () => void }) {
  const { data, error, reload } = useApi<FlowView>(`/api/flows/flow?id=${id}`);
  if (data === null) return <div className="fl-main">{error === null ? <Waiting text="讀取流程中" /> : <LoadFailed error={error} onRetry={reload} />}</div>;
  return <Editor from={data} agents={agents} onSaved={onChanged} />;
}

interface Source {
  id: number | null;
  rev: number | null;
  name: string;
  def: FlowDef;
}

function Editor({ from, agents, onSaved }: { from: Source; agents: string[]; onSaved: () => void }) {
  const api = useHostApi();
  const go = useGo();
  const act = useAction();
  // 存起來的內容 (每次儲存後更新)
  const [first, setFirst] = useState(from);
  const [def, setDef] = useState(first.def);
  const [name, setName] = useState(first.name);
  const [starting, setStarting] = useState(false);
  const [removing, setRemoving] = useState(false);
  const dirty = first.id === null || name !== first.name || JSON.stringify(def) !== JSON.stringify(first.def);
  useUnsaved(dirty ? 1 : 0);
  const problem = checkFlow(def);
  const nameError = checkLabel(name);
  const versions = useApi<FlowVersion[]>(first.id === null ? null : `/api/flows/versions?id=${first.id}`);
  const latest = useRef({ name, def });
  latest.current = { name, def };
  const save = async () => {
    const next = { name: nfc(name).trim(), def: defBody(def) };
    await act.run(async () => {
      const saved = await api<{ id: number; rev: number }>("/api/flows/save", { method: "POST", body: { ...(first.id === null ? {} : { id: first.id, rev: first.rev }), ...next } });
      onSaved();
      if (first.id === null && latest.current.def === def && latest.current.name === name) {
        discardUnsaved();
        go({ page: "flows", open: { kind: "flow", id: saved.id } }, true);
        return;
      }
      setFirst({ ...saved, ...next });
      versions.reload();
      // 儲存中又改過的不蓋掉
      setName((s) => (s === name ? next.name : s));
      setDef((d) => (d === def ? next.def : d));
    }, "已儲存");
  };
  const restore = (v: FlowVersion) =>
    act.run(async () => {
      await api("/api/flows/restore", { method: "POST", body: { id: first.id, rev: first.rev, to: v.rev } });
      const now = await api<FlowView>(`/api/flows/flow?id=${first.id}`);
      onSaved();
      versions.reload();
      setFirst(now);
      setName(now.name);
      setDef(now.def);
    }, `已還原到 ${shortTime(v.saved_ms, Date.now())} 的版本`);
  return (
    <Workbench
      def={def}
      onChange={setDef}
      agents={agents}
      settings={
        <>
          <FlowSettings def={def} onChange={setDef} name={name} onName={setName} nameError={name === "" ? null : nameError} />
          <Versions list={versions.data ?? []} busy={act.busy} dirty={dirty} onRestore={(v) => void restore(v)} />
        </>
      }
      problem={problem}
      error={act.error}
      onCloseError={() => act.setError(null)}
      notice={act.notice}
      title={<h2>{name.trim() === "" ? "未命名" : clean(name)}</h2>}
      commands={
        first.id !== null && (
          <>
            <Cmd icon="play" label="執行" disabled={dirty} onClick={() => setStarting(true)} />
            <Cmd icon="x" label="刪除流程" danger disabled={act.busy} onClick={() => setRemoving(true)} />
          </>
        )
      }
      hint={dirty && first.id !== null ? "有未儲存的變更" : null}
      buttons={
        <Btn primary paused={act.busy} disabled={!dirty || problem !== null || nameError !== null} onClick={() => void save()}>
          儲存流程
        </Btn>
      }
    >
      {starting && first.id !== null && <StartDialog id={first.id} name={first.name} onClose={() => setStarting(false)} />}
      <Confirm
        message={removing ? `刪除流程「${clean(first.name)}」？` : null}
        title="刪除流程"
        confirmLabel="確認刪除"
        facts={[["之後", "進行中的執行照常做完"]]}
        onCancel={() => setRemoving(false)}
        onConfirm={() => {
          setRemoving(false);
          void act.run(() => api("/api/flows/remove", { method: "POST", body: { id: first.id } })).then((ok) => {
            if (!ok) return;
            discardUnsaved();
            onSaved();
            go({ page: "flows", open: null }, true);
          });
        }}
      />
    </Workbench>
  );
}

/** 畫布與右側的面板：修改存起來的流程，或一次執行的流程 */
function Workbench({ def, onChange, agents, settings, locked, problem, title, commands, hint = null, buttons, error, onCloseError, notice, children }: { def: FlowDef; onChange: (d: FlowDef) => void; agents: string[]; settings: React.ReactNode; locked?: (node: string) => boolean; problem: ReturnType<typeof checkFlow>; title: React.ReactNode; /** 儲存以外的動作 */ commands?: React.ReactNode; hint?: string | null; buttons: React.ReactNode; error: string | null; onCloseError: () => void; notice?: string | null; children?: React.ReactNode }) {
  const [picked, setPicked] = useState<Picked>(null);
  const node = picked !== null && "node" in picked ? def.nodes.find((n) => n.id === picked.node) : undefined;
  const bad = problem && def.nodes.find((n) => n.id === problem.node);
  return (
    <div className="fl-main">
      <div className="fl-bar">
        {title}
        <span className="sp" />
        {hint !== null && <span className="c-warn ag-dirty">{hint}</span>}
        {buttons}
      </div>
      <CmdBar>
        <Cmd
          icon="add"
          label="新增步驟"
          disabled={def.nodes.length >= MAX_NODES}
          onClick={() => {
            const next = addNode(def, agents.slice(0, 1), node?.id ?? null);
            onChange(next.def);
            setPicked({ node: next.id });
          }}
        />
        {commands}
      </CmdBar>
      <MessageBar error={error} notice={notice} onClose={error ? onCloseError : undefined} />
      {problem && (
        <p className="fl-problem" role="status">
          <Icon name="alert" size={14} />
          {bad ? (
            <>
              <button type="button" className="linkbtn" onClick={() => setPicked({ node: bad.id })}>
                {clean(bad.name) || "未命名的步驟"}
              </button>
              ：{problem.text}
            </>
          ) : (
            problem.text
          )}
        </p>
      )}
      <div className="fl-work">
        <FlowCanvas
          def={def}
          picked={picked}
          onPick={setPicked}
          onMove={(id, at) => onChange({ ...def, nodes: def.nodes.map((n) => (n.id === id ? { ...n, ...at } : n)) })}
          onLink={(from, to) => onChange(connect(def, from, to))}
        />
        <PanelSplitter />
        <aside className="fl-panel" aria-label={node ? "步驟" : picked ? "連線" : "流程的設定"}>
          {node ? <NodeEditor key={node.id} def={def} node={node} agents={agents} locked={locked?.(node.id) ?? false} onChange={onChange} onPick={setPicked} /> : picked !== null && "edge" in picked ? <EdgeEditor def={def} edge={picked.edge} onChange={onChange} onPick={setPicked} /> : settings}
        </aside>
      </div>
      {children}
    </div>
  );
}

function StartDialog({ id, name, onClose }: { id: number; name: string; onClose: () => void }) {
  const api = useHostApi();
  const go = useGo();
  const [text, setText] = useState("");
  const [errors, setErrors] = useState<Errors>({});
  return (
    <AddDialog
      open
      large
      title={`執行「${clean(name)}」`}
      submitLabel="開始"
      onClose={onClose}
      errors={errors}
      setErrors={setErrors}
      validate={() => ({ text: checkBody(text, MAX_TEXT) })}
      send={async () => {
        const run = await api<{ id: number }>("/api/flows/start", { method: "POST", body: { id, text: nfc(text) } });
        onClose();
        go({ page: "flows", open: { kind: "run", id: run.id } });
      }}
    >
      <Field label="任務" htmlFor="fl-task" error={errors.text}>
        <textarea id="fl-task" name="text" rows={7} aria-invalid={errors.text ? true : undefined} value={text} onChange={(e) => setText(e.target.value)} />
      </Field>
    </AddDialog>
  );
}

// ---------------------------------------------------------------- 執行

function Run({ id, agents }: { id: number; agents: string[] }) {
  const api = useHostApi();
  const { data, error, reload } = useApi<FlowRunDetail>(`/api/flows/run?id=${id}`, POLL);
  const act = useAction();
  const [picked, setPicked] = useState<Picked>(null);
  const [editing, setEditing] = useState(false);
  // 需要你的步驟自動開啟：等到的那一刻才換；正在處理的還在等時不換，寫到一半的說明不會不見
  const you = data && needsYou(data);
  const all = data ? waiting(data).join(" ") : "";
  useEffect(() => {
    if (you) setPicked((p) => (p !== null && "node" in p && all.split(" ").includes(p.node) ? p : { node: you }));
  }, [you, all]);
  if (data === null) return <div className="fl-main">{error === null ? <Waiting text="讀取執行紀錄中" /> : <LoadFailed error={error} onRetry={reload} />}</div>;
  const send = (a: RunAct, done?: string) =>
    act.run(() => api("/api/flows/act", { method: "POST", body: { id, do: a } }), done).then((ok) => {
      reload();
      return ok;
    });
  if (editing) return <RunEditor run={data} agents={agents} error={act.error} busy={act.busy} onCloseError={() => act.setError(null)} onCancel={() => setEditing(false)} onSave={(def, rev) => void send({ action: "edit", def, rev }, "已套用到這次執行").then((ok) => ok && setEditing(false))} />;
  const state = runState(data.run.status);
  const over = data.run.status === "done";
  const node = picked !== null && "node" in picked ? data.def.nodes.find((n) => n.id === picked.node) : undefined;
  return (
    <div className="fl-main">
      <div className="fl-bar">
        <h2>{clean(data.run.name)}</h2>
        <Dot tone={state.tone}>{state.label}</Dot>
      </div>
      {!over && (
        <CmdBar>
          {data.run.status === "stopped" ? <Cmd icon="play" label="繼續" disabled={act.busy} onClick={() => void send({ action: "resume" })} /> : <Cmd icon="x" label="停止" danger disabled={act.busy} onClick={() => void send({ action: "stop" })} />}
          <Cmd icon="edit" label="修改這次的流程" onClick={() => setEditing(true)} />
        </CmdBar>
      )}
      <MessageBar error={act.error ?? error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <div className="fl-work">
        <FlowCanvas def={data.def} run={data} picked={picked} onPick={setPicked} />
        <PanelSplitter />
        <aside className="fl-panel" aria-label={node ? "步驟" : "任務"}>
          {node ? (
            <>
              <h3 className="fl-h">{clean(node.name)}</h3>
              <StepHistory run={data} node={node.id} busy={act.busy} act={(a) => void send(a)} />
            </>
          ) : (
            <>
              <h3 className="fl-h">任務</h3>
              <Txt className="fl-text" value={data.run.text} />
              {data.run.status === "stuck" && (
                <>
                  <p>沒有步驟能開始：可能在等不會走到的步驟。</p>
                  <Jump run={data} from={null} busy={act.busy} act={(a) => void send(a)} />
                </>
              )}
            </>
          )}
        </aside>
      </div>
    </div>
  );
}

function RunEditor({ run, agents, error, busy, onCloseError, onCancel, onSave }: { run: FlowRunDetail; agents: string[]; error: string | null; busy: boolean; onCloseError: () => void; onCancel: () => void; onSave: (d: FlowDef, rev: string) => void }) {
  const [{ def: first, rev }] = useState(run);
  const [def, setDef] = useState(first);
  const dirty = JSON.stringify(def) !== JSON.stringify(first);
  useUnsaved(dirty ? 1 : 0);
  const problem = checkFlow(def);
  return (
    <Workbench
      def={def}
      onChange={setDef}
      agents={agents}
      settings={<FlowSettings def={def} onChange={setDef} />}
      locked={(id) => ["run", "wait", "limit", "failed"].includes(lastStep(run, id)?.state ?? "")}
      problem={problem}
      error={error}
      onCloseError={onCloseError}
      title={<h2>修改這次的流程</h2>}
      buttons={
        <>
          <Btn primary paused={busy} disabled={!dirty || problem !== null} onClick={() => onSave(defBody(def), rev)}>
            套用
          </Btn>
          <Btn onClick={onCancel}>取消</Btn>
        </>
      }
    />
  );
}
