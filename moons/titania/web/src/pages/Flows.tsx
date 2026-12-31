// 流程頁 (#/flows，docs/web/flows.md)，版面同 Agent 頁：清單 (卡片與執行紀錄)、一個流程 (左側選單：流程圖、執行紀錄、版本)、一次執行。

import { useEffect, useRef, useState, type ReactNode } from "react";
import type { AgentView, FlowDef, FlowList, FlowRun, FlowRunDetail, FlowVersion, FlowView } from "../api/types";
import { AddDialog, type Errors } from "../components/AddDialog";
import { AgentAvatar } from "../components/AgentAvatar";
import { FlowCanvas, FlowThumb, type Picked } from "../components/FlowCanvas";
import { EdgeEditor, FlowSettings, Jump, NodeEditor, StepHistory, Versions, type RunAct } from "../components/FlowPanel";
import { HostPick } from "../components/HostBar";
import { Icon } from "../components/Icon";
import { Waiting } from "../components/Orbit";
import { POLL } from "../components/OverviewContext";
import { Splitter } from "../components/Splitter";
import { Btn, Cmd, CmdBar, CmdSep, Confirm, DetailTitle, Dialog, Dot, Dropdown, Field, LoadFailed, MessageBar, SubNav, Txt } from "../components/ui";
import { farOptions } from "../lib/coordinate";
import { addNode, cardRun, checkBody, checkFlow, checkLabel, connect, defBody, freeName, lastStep, MAX_LABEL, MAX_NODES, MAX_TEXT, needsYou, runLabel, runState, shapeDef, template, TEMPLATES, waiting, type Template } from "../lib/flows";
import { shortTime } from "../lib/format";
import { useGo, useHostApi, useHref, useRemotes } from "../lib/hosts";
import { flowPanelWidth } from "../lib/prefs";
import { FLOW_STATUSES, type FlowOpen, type FlowSection, type FlowStatus } from "../lib/router";
import { clean } from "../lib/text";
import { discardUnsaved, useUnsaved } from "../lib/unsaved";
import { useUrlFilter } from "../lib/urlFilter";
import { useAction, useApi } from "../lib/useApi";
import { nfc } from "../lib/validate";
import { RefText } from "../components/RefText";

const panelRoom = (work: HTMLElement) => Math.floor(work.clientWidth / 2);
/** 流程圖與右側面板之間 (窄時上下排列，不顯示) */
const PanelSplitter = () => <Splitter store={flowPanelWidth} name="--fl-panel-w" grow={-1} room={panelRoom} label="面板的寬度" />;

/** 執行超過這麼多筆才顯示狀態的篩選 */
const RUN_FILTER_FROM = 5;

/** `from`：這次的網址 (lib/urlFilter) */
export function Flows({ open, status, section, from }: { open: FlowOpen | null; status?: FlowStatus; section?: FlowSection; from?: object }) {
  const list = useApi<FlowList>("/api/flows", { ...POLL, keep: true });
  const data = useApi<AgentView[]>("/api/agents", POLL).data;
  const far = farOptions(useRemotes<AgentView[]>("/api/agents"));
  const own = data?.map((a) => a.name) ?? null;
  const agents = [...(own ?? []), ...far];
  if (open?.kind === "flow") return <Saved key={open.id} id={open.id} section={section} status={status} runs={list.data?.runs.filter((r) => r.flow === open.id) ?? null} runsError={list.error} agents={agents} onChanged={list.reload} />;
  if (open?.kind === "run") return <Run key={open.id} id={open.id} status={status} flows={list.data?.flows.map((f) => f.id) ?? []} agents={agents} />;
  return <Overview list={list} agents={own} adding={open?.kind === "new"} status={status} from={from} />;
}

/** 標題與麵包屑；手機沒有麵包屑，改用返回鈕 */
function Title({ status, more, back, children }: { status?: FlowStatus; more?: { label: string; href: string }; /** 沒有寫時回到清單 */ back?: string; children: ReactNode }) {
  const list = useHref()({ page: "flows", open: null, status });
  return (
    <DetailTitle
      parent="流程"
      parentHref={list}
      more={more && [more]}
      title={
        <span className="fl-title">
          <a className="btn sm fl-back" href={back ?? more?.href ?? list} aria-label="回到上一層">
            <Icon name="left" />
          </a>
          {children}
        </span>
      }
    />
  );
}

// ---------------------------------------------------------------- 清單與新增

function Overview({ list, agents, adding, status: urlStatus, from }: { list: ReturnType<typeof useApi<FlowList>>; /** null：還沒讀到 */ agents: string[] | null; adding: boolean; status?: FlowStatus; from?: object }) {
  const href = useHref();
  const go = useGo();
  const [notice, setNotice] = useState<string | null>(null);
  const [{ status }, set] = useUrlFilter<{ status?: FlowStatus }>(from, { status: urlStatus }, (f) => href({ page: "flows", open: adding ? { kind: "new" } : null, status: f.status }));
  const flows = list.data?.flows ?? [];
  const every = list.data?.runs ?? [];
  const runs = status === undefined ? every : every.filter((r) => r.status === status);
  const states = FLOW_STATUSES.filter((x) => x === status || every.some((r) => r.status === x));
  return (
    <div className="page">
      <div className="title">
        <h1>流程</h1>
        <HostPick at="title" />
      </div>
      <CmdBar>
        <Cmd icon="add" label="新增流程" onClick={() => go({ page: "flows", open: { kind: "new" }, status })} />
        <CmdSep />
        <Cmd icon="refresh" label="重新整理" onClick={list.reload} busy={list.refreshing} />
      </CmdBar>
      <MessageBar error={list.data === null ? null : list.error} notice={notice} />
      <div className="page-body">
        {list.data === null && (list.error !== null ? <LoadFailed error={list.error} onRetry={list.reload} /> : <Waiting text="讀取流程中" />)}
        {list.data !== null && flows.length === 0 && <div className="empty">還沒有流程</div>}
        <div className="cards">
          {flows.map((f) => {
            const run = cardRun(every, f.id);
            return (
              <article key={f.id} className="acard">
                <a className="ag-open" href={href({ page: "flows", open: { kind: "flow", id: f.id }, status })} aria-label={`${clean(f.name)} 的詳細`} />
                {f.shape && <FlowThumb def={shapeDef(f.shape)} />}
                <div className="ah">
                  <h2 title={clean(f.name)}>
                    <Txt value={f.name} />
                  </h2>
                  <span className="sp" />
                  {run && <Dot tone={runLabel(run).tone}>{runLabel(run).label}</Dot>}
                </div>
                <div className="fl-who-l">
                  <span className="dim">{f.steps} 步</span>
                  {f.shape?.agents.map((a) => (
                    <span key={a} role="img" aria-label={clean(a)} title={clean(a)}>
                      <AgentAvatar name={a} size="sm" />
                    </span>
                  ))}
                </div>
              </article>
            );
          })}
        </div>
        {(every.length > 0 || status !== undefined) && (
          <section className="fl-runs" aria-label="執行紀錄">
            <div className="fl-bar">
              <h2>執行紀錄</h2>
              {(every.length > RUN_FILTER_FROM || status !== undefined) && (
                <Dropdown label="狀態" value={status ?? ""} options={[{ value: "" as const, label: "全部" }, ...states.map((x) => ({ value: x, label: runState(x).label }))]} onChange={(v) => set({ status: v === "" ? undefined : v })} />
              )}
            </div>
            <Runs runs={runs} status={status} named empty="沒有符合的執行紀錄" />
          </section>
        )}
      </div>
      <NewFlow open={adding} agents={agents} taken={flows.map((f) => f.name)} onSaved={list.reload} onLate={(name) => setNotice(`已新增 ${name}`)} onClose={(made) => go(made === null ? { page: "flows", open: null, status } : { page: "flows", open: { kind: "flow", id: made } }, true)} />
    </div>
  );
}

/** 執行紀錄；`named`：列出是哪個流程 */
function Runs({ runs, status, named = false, empty }: { runs: readonly FlowRun[]; status?: FlowStatus; named?: boolean; empty: string }) {
  const href = useHref();
  const now = Date.now();
  if (runs.length === 0) return <div className="empty">{empty}</div>;
  return (
    <ul className="fl-rows">
      {runs.map((r) => (
        <li key={r.id}>
          <a href={href({ page: "flows", open: { kind: "run", id: r.id }, status })}>
            <Txt value={r.text} />
          </a>
          {named && (
            <span className="dim fl-of" title={clean(r.name)}>
              <Txt value={r.name} />
            </span>
          )}
          <span className="fl-st">
            <Dot tone={runLabel(r).tone}>{runLabel(r).label}</Dot>
          </span>
          <span className="dim fl-at">{shortTime(r.updated_ms, now)}</span>
        </li>
      ))}
    </ul>
  );
}

/** 新增流程：名稱與範本，存好後開啟它的頁面。`onClose` 的 made：新流程的 id，取消時為 null */
function NewFlow({ open, agents, taken, onSaved, onLate, onClose }: { open: boolean; agents: string[] | null; taken: readonly string[]; onSaved: () => void; /** 送出中已關閉對話框 (不換頁) */ onLate: (name: string) => void; onClose: (made: number | null) => void }) {
  const api = useHostApi();
  const href = useHref();
  const [from, setFrom] = useState<Template>("standard");
  // null：還沒改過，跟著範本
  const [typed, setTyped] = useState<string | null>(null);
  const [errors, setErrors] = useState<Errors>({});
  const made = useRef<number | null>(null);
  // 每次開啟都從頭填；由上一頁關閉時也算
  const shown = useRef(0);
  useEffect(() => {
    if (!open) return;
    shown.current += 1;
    made.current = null;
    setFrom("standard");
    setTyped(null);
    setErrors({});
    return () => {
      shown.current += 1;
    };
  }, [open]);
  const name = typed ?? freeName(from === "blank" ? "新流程" : TEMPLATES.find((t) => t.key === from)!.name, taken);
  if (agents === null || agents.length === 0)
    return (
      <Dialog open={open} title="新增流程" onClose={() => onClose(null)}>
        <div className="dialog-b">
          {agents === null ? (
            <Waiting text="讀取範本中" />
          ) : (
            <div className="empty">
              沒有設定好的 Agent
              <span className="empty-act">
                <a className="btn" href={href({ page: "agents" })}>
                  <Icon name="add" />
                  新增 Agent
                </a>
              </span>
            </div>
          )}
        </div>
        <div className="dialog-f">
          <Btn onClick={() => onClose(null)}>取消</Btn>
        </div>
      </Dialog>
    );
  return (
    <AddDialog
      open={open}
      large
      title="新增流程"
      onClose={() => onClose(made.current)}
      errors={errors}
      setErrors={setErrors}
      validate={() => ({ name: checkLabel(name) })}
      send={async () => {
        const at = shown.current;
        const label = nfc(name).trim();
        const saved = await api<{ id: number }>("/api/flows/save", { method: "POST", body: { name: label, def: defBody(template(from, agents)) } });
        onSaved();
        if (shown.current === at) made.current = saved.id;
        else onLate(label);
      }}
    >
      <Field label="名稱" htmlFor="fl-new-name" error={errors.name}>
        <input id="fl-new-name" name="name" value={name} maxLength={MAX_LABEL * 2} aria-invalid={errors.name ? true : undefined} onChange={(e) => setTyped(e.target.value)} autoComplete="off" autoFocus />
      </Field>
      <fieldset className="fl-tpls">
        <legend className="field-l">範本</legend>
        {TEMPLATES.map((t) => (
          <label key={t.key} className="acard fl-tpl">
            <input type="radio" name="template" checked={from === t.key} onChange={() => setFrom(t.key)} />
            <FlowThumb def={template(t.key, agents)} />
            <strong>{t.name}</strong>
            <span className="dim">{t.about}</span>
          </label>
        ))}
      </fieldset>
    </AddDialog>
  );
}

// ---------------------------------------------------------------- 一個流程

interface OfFlow {
  section?: FlowSection;
  status?: FlowStatus;
  /** 這個流程的執行；null：還沒讀到 */
  runs: readonly FlowRun[] | null;
  runsError: string | null;
  agents: string[];
  onChanged: () => void;
}

function Saved({ id, ...rest }: OfFlow & { id: number }) {
  const { data, error, reload } = useApi<FlowView>(`/api/flows/flow?id=${id}`);
  if (data !== null) return <Editor from={data} {...rest} />;
  return (
    <div className="page">
      <Title status={rest.status}>流程</Title>
      <div className="fl-body">{error === null ? <Waiting text="讀取流程中" /> : <LoadFailed error={error} onRetry={reload} />}</div>
    </div>
  );
}

function Editor({ from, section = "map", status, runs, runsError, agents, onChanged }: Omit<OfFlow, "section"> & { from: FlowView; section?: FlowSection | "map" }) {
  const href = useHref();
  const api = useHostApi();
  const go = useGo();
  const act = useAction();
  // 存起來的內容 (每次儲存後更新)
  const [first, setFirst] = useState<Pick<FlowView, "id" | "rev" | "name" | "def">>(from);
  const [def, setDef] = useState(first.def);
  const [name, setName] = useState(first.name);
  const [starting, setStarting] = useState(false);
  const [removing, setRemoving] = useState(false);
  const dirty = name !== first.name || JSON.stringify(def) !== JSON.stringify(first.def);
  useUnsaved(dirty ? 1 : 0);
  const problem = checkFlow(def);
  const nameError = checkLabel(name);
  const versions = useApi<FlowVersion[]>(`/api/flows/versions?id=${first.id}`);
  const latest = useRef({ name, def });
  latest.current = { name, def };
  const show = (f: typeof first) => {
    setFirst(f);
    setName(f.name);
    setDef(f.def);
  };
  const read = () => api<FlowView>(`/api/flows/flow?id=${first.id}`);
  const save = () =>
    act.run(async () => {
      const next = { name: nfc(name).trim(), def: defBody(def) };
      const saved = await api<{ id: number; rev: number }>("/api/flows/save", { method: "POST", body: { id: first.id, rev: first.rev, ...next } });
      onChanged();
      setFirst({ ...saved, ...next });
      versions.reload();
      // 儲存中又改過的不蓋掉
      setName((s) => (s === name ? next.name : s));
      setDef((d) => (d === def ? next.def : d));
    }, "已儲存");
  const restore = (v: FlowVersion) =>
    act.run(async () => {
      await api("/api/flows/restore", { method: "POST", body: { id: first.id, rev: first.rev, to: v.rev } });
      const now = await read();
      onChanged();
      versions.reload();
      show(now);
    }, `已還原到 ${shortTime(v.saved_ms, Date.now())} 的版本`);
  // 有未儲存的變更時不換掉內容
  const refresh = () => {
    onChanged();
    versions.reload();
    if (dirty) return;
    void act.run(async () => {
      const now = await read();
      if (latest.current.def === def && latest.current.name === name) show(now);
    });
  };
  const link = (x?: FlowSection) => href({ page: "flows", open: { kind: "flow", id: first.id }, section: x, status });
  return (
    <div className="page">
      <Title status={status}>{name.trim() === "" ? "未命名" : <Txt value={name} />}</Title>
      <CmdBar>
        <Cmd icon="play" label="執行" disabled={dirty} onClick={() => setStarting(true)} />
        <Cmd icon="x" label="刪除流程" danger disabled={act.busy} onClick={() => setRemoving(true)} />
        <CmdSep />
        <Cmd icon="refresh" label="重新整理" onClick={refresh} busy={versions.refreshing} />
      </CmdBar>
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <div className="side">
        <SubNav
          label="流程的區塊"
          current={section}
          items={[
            { key: "map", label: "流程圖", href: link() },
            { key: "runs", label: "執行紀錄", href: link("runs") },
            { key: "versions", label: "版本", href: link("versions") },
          ]}
        />
        <div className="side-main fl-body">
          {section === "map" && <Workbench def={def} onChange={setDef} agents={agents} problem={problem} settings={<FlowSettings def={def} onChange={setDef} name={name} onName={setName} nameError={name === "" ? null : nameError} />} />}
          {section === "runs" && (runs !== null ? <Runs runs={runs} empty="還沒有執行過" /> : runsError !== null ? <LoadFailed error={runsError} onRetry={onChanged} /> : <Waiting text="讀取執行紀錄中" />)}
          {section === "versions" && (versions.data !== null ? <Versions list={versions.data} busy={act.busy} dirty={dirty} onRestore={(v) => void restore(v)} /> : versions.error !== null ? <LoadFailed error={versions.error} onRetry={versions.reload} /> : <Waiting text="讀取版本中" />)}
          {(section === "map" || dirty) && (
            <SaveBar dirty={dirty}>
              <Btn primary paused={act.busy} disabled={!dirty || problem !== null || nameError !== null} onClick={() => void save()}>
                儲存流程
              </Btn>
              {dirty && (
                <Btn disabled={act.busy} onClick={() => show(first)}>
                  取消
                </Btn>
              )}
            </SaveBar>
          )}
        </div>
      </div>
      {starting && <StartDialog id={first.id} name={first.name} onClose={() => setStarting(false)} />}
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
            onChanged();
            go({ page: "flows", open: null, status }, true);
          });
        }}
      />
    </div>
  );
}

/** 底部的儲存列，同 Agent 頁 */
function SaveBar({ dirty, children }: { dirty: boolean; children: ReactNode }) {
  return (
    <div className={dirty ? "ag-actions ag-save dirty" : "ag-actions ag-save"}>
      {dirty && <span className="c-warn ag-dirty">有未儲存的變更</span>}
      <span className="sp" />
      {children}
    </div>
  );
}

const hasPicked = (def: FlowDef, p: Picked): boolean => p !== null && ("node" in p ? def.nodes.some((n) => n.id === p.node) : def.edges.some((e) => e.from === p.edge.from && e.to === p.edge.to && e.when === p.edge.when));

/** 畫布與右側的面板：修改存起來的流程，或一次執行的流程 */
function Workbench({ def, onChange, agents, settings, locked, problem }: { def: FlowDef; onChange: (d: FlowDef) => void; agents: string[]; settings: ReactNode; locked?: (node: string) => boolean; problem: ReturnType<typeof checkFlow> }) {
  const [choice, setPicked] = useState<Picked>(null);
  // 取消、還原或重新整理後，選著的可能已經不在
  const picked = hasPicked(def, choice) ? choice : null;
  const node = picked !== null && "node" in picked ? def.nodes.find((n) => n.id === picked.node) : undefined;
  const bad = problem && def.nodes.find((n) => n.id === problem.node);
  return (
    <div className="fl-main">
      <div className="fl-bar">
        <Btn
          disabled={def.nodes.length >= MAX_NODES}
          onClick={() => {
            const next = addNode(def, agents.slice(0, 1), node?.id ?? null);
            onChange(next.def);
            setPicked({ node: next.id });
          }}
        >
          <Icon name="add" />
          新增步驟
        </Btn>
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
      </div>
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

function Run({ id, status, flows, agents }: { id: number; status?: FlowStatus; /** 還在的流程 */ flows: readonly number[]; agents: string[] }) {
  const api = useHostApi();
  const href = useHref();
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
  if (data === null)
    return (
      <div className="page">
        <Title status={status}>執行紀錄</Title>
        <div className="fl-body">{error === null ? <Waiting text="讀取執行紀錄中" /> : <LoadFailed error={error} onRetry={reload} />}</div>
      </div>
    );
  const send = (a: RunAct, done?: string) =>
    act.run(() => api("/api/flows/act", { method: "POST", body: { id, do: a } }), done).then((ok) => {
      reload();
      return ok;
    });
  const { flow, name, text } = data.run;
  // 流程可能已經刪除
  const parent = flows.includes(flow) ? { label: clean(name), href: href({ page: "flows", open: { kind: "flow", id: flow }, status }) } : undefined;
  if (editing) return <RunEditor title={<Title status={status} more={parent}>修改這次的流程</Title>} run={data} agents={agents} error={act.error} busy={act.busy} onCloseError={() => act.setError(null)} onCancel={() => setEditing(false)} onSave={(def, rev) => void send({ action: "edit", def, rev }, "已套用到這次執行").then((ok) => ok && setEditing(false))} />;
  const state = runLabel(data.run);
  const over = data.run.status === "done";
  const node = picked !== null && "node" in picked ? data.def.nodes.find((n) => n.id === picked.node) : undefined;
  return (
    <div className="page">
      <Title status={status} more={parent}>
        <span className="ellipsis" title={clean(text)}>
          <Txt value={text} />
        </span>
      </Title>
      {!over && (
        <CmdBar>
          {data.run.status === "stopped" ? <Cmd icon="play" label="繼續" disabled={act.busy} onClick={() => void send({ action: "resume" })} /> : <Cmd icon="x" label="停止" danger disabled={act.busy} onClick={() => void send({ action: "stop" })} />}
          <Cmd icon="edit" label="修改這次的流程" onClick={() => setEditing(true)} />
        </CmdBar>
      )}
      <MessageBar error={act.error ?? error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <div className="fl-body">
        <p className="ag-meta">
          <Dot tone={state.tone}>{state.label}</Dot>
          <span className="dim">{shortTime(data.run.updated_ms, Date.now())}</span>
        </p>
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
                <RefText className="fl-text" value={data.run.text} />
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
    </div>
  );
}

function RunEditor({ title, run, agents, error, busy, onCloseError, onCancel, onSave }: { title: ReactNode; run: FlowRunDetail; agents: string[]; error: string | null; busy: boolean; onCloseError: () => void; onCancel: () => void; onSave: (d: FlowDef, rev: string) => void }) {
  const [{ def: first, rev }] = useState(run);
  const [def, setDef] = useState(first);
  const dirty = JSON.stringify(def) !== JSON.stringify(first);
  useUnsaved(dirty ? 1 : 0);
  const problem = checkFlow(def);
  return (
    <div className="page">
      {title}
      <MessageBar error={error} onClose={error ? onCloseError : undefined} />
      <div className="fl-body">
        <Workbench def={def} onChange={setDef} agents={agents} settings={<FlowSettings def={def} onChange={setDef} />} locked={(id) => ["run", "wait", "limit", "failed"].includes(lastStep(run, id)?.state ?? "")} problem={problem} />
        <SaveBar dirty={dirty}>
          <Btn primary paused={busy} disabled={!dirty || problem !== null} onClick={() => onSave(defBody(def), rev)}>
            套用
          </Btn>
          <Btn onClick={onCancel}>取消</Btn>
        </SaveBar>
      </div>
    </div>
  );
}
