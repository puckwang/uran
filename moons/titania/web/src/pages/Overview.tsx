// 總覽 (#/)：可自訂的 widget (4 欄格線)。順序、大小、隱藏、時間範圍與各 widget 的設定存在這個瀏覽器 (lib/dashboard.ts)。
// 頂端列固定 (不是 widget)：狀態、訂閱配額、更新、時間範圍、自訂。
// 細節在右側的側邊欄 (widget 標題、Agent、Environment、任務)，要更詳細再開到該頁；側邊欄可放大到視窗的 50%。
// 隱藏的 widget 不讀取資料；畫面只用 SVG 屬性與 class (CSP 不允許 style 屬性)。

import { useEffect, useMemo, useRef, useState, type DragEvent, type ReactNode } from "react";
import type { DashboardView, QuotaView, SystemView, UsageView } from "../api/types";
import { Icon, type IconName } from "../components/Icon";
import { POLL, useOverview } from "../components/OverviewContext";
import { Blade, BladeTools, Btn, InfoTip, LoadBar, MessageBar, Tip, Txt } from "../components/ui";
import { defaultLayout, dropItem, loadLayout, moveItem, RANGES, saveLayout, setItem, TALL, type Layout, type WidgetId, type WidgetItem, type WidgetSize } from "../lib/dashboard";
import { formatClock, formatHm } from "../lib/format";
import { loadPref, savePref } from "../lib/prefs";
import { go, href } from "../lib/router";
import { useAction, useApi } from "../lib/useApi";
import { stampOf, useArrival, useTick } from "../lib/stamp";
import { useConnection } from "../lib/stream";
import { StateBar, STATES, useBoard } from "./BoardWidgets";
import { CARD_DEFAULT, DONE_DEFAULT, useCardMin, useDoneMin } from "../lib/cardWidth";
import {
  AgentBlade,
  AgentsBody,
  AgentsSettings,
  AuditBody,
  EnvBlade,
  StatusBlade,
  QueueSettings,
  RecentSettings,
  EnvsBody,
  ForwardBody,
  GitlabBody,
  LogsBody,
  NetworkBody,
  PortiaBody,
  RowBlade,
  ROW_HINT_ID,
  QuotaBody,
  QuotaRow,
  RANGE_LABEL,
  ReposBody,
  ReviewBody,
  SecurityBody,
  SupervisorBody,
  SystemAside,
  SystemBody,
  SystemSettings,
  TrendBody,
  TrendSettings,
  type BladeTarget,
  type Shared,
} from "./OverviewWidgets";
import { TaskPanel } from "./Tasks";
import { GitLabDetail } from "./GitLab";
import { GitLabMineBody, GitLabWatchBody } from "./GitLabWidgets";
import { GITLAB_QUERY, type ItemRef } from "../lib/gitlab";

const refLabel = (r: ItemRef) => `${r.kind === "mr" ? "MR !" : "Issue #"}${r.iid}`;

export { systemHealth } from "../lib/dashboard";

const SIZE_LABEL: Record<WidgetSize, string> = { 1: "小", 2: "中", 4: "大" };
/** 側邊欄是否放大到視窗的 50% (存在這個瀏覽器) */
const BLADE_HALF_KEY = "uran.dashBladeHalf";

/** widget 的資料來源 (標題旁的「上次更新」)：總覽 (處理序列等)、總覽資料、系統、配額 */
type Src = "overview" | "dash" | "sys" | "quota";

interface WidgetDef {
  name: string;
  /** 主要的資料來源；沒有時 (widget 自己讀取的) 不顯示上次更新 */
  src?: Src;
  icon: IconName;
  /** 完整頁面 (側邊欄的「開啟頁面」) */
  to?: string;
  /** 說明 (標題旁的 ⓘ) */
  info?: string;
  /** 沒有內容時整個 widget 隱藏 (自訂模式仍顯示) */
  empty?: (s: Shared) => boolean;
  /** 右上角 (標題同一列) */
  aside?: (s: Shared) => ReactNode;
  /** 齒輪：widget 的設定 (浮動視窗) */
  settings?: (s: Shared) => ReactNode;
  /** `full`：側邊欄的完整版 */
  body: (s: Shared, full: boolean) => ReactNode;
}

const WIDGETS: Record<WidgetId, WidgetDef> = {
  queue: { src: "overview",
    name: "處理序列",
    icon: "grid",
    to: "#/tasks",
    info: "需要處理的與執行中的 session 各一張卡片 (最多兩列)，等待中的任務用縮小版列在下方 (! 為要你處理才會動的原因)。只在需要處理的卡片上就地核准、拒絕、取消。",
    settings: (s) => <QueueSettings s={s} />,
    aside: (s) =>
      s.board.queueHidden > 0 ? (
        <Btn className="sm" onClick={() => s.open({ kind: "widget", id: "queue" })}>
          展開全部 (另有 {s.board.queueHidden} 張)
        </Btn>
      ) : null,
    body: (s, full) => s.board.queue(full),
  },
  recent: { src: "overview", name: "完成序列", icon: "check", to: "#/tasks", info: "最近 12 筆結束的執行，新的在前：第一列為卡片，其餘一行一筆 (齒輪可改縮小版或卡片)；點 # 在側邊欄開啟。", settings: (s) => <RecentSettings s={s} />, body: (s, full) => s.board.recent(full) },
  system: { src: "sys",
    name: "系統",
    icon: "server",
    to: "#/system",
    info: "CPU、RAM、Swap 依 Agent、Environment 容器本身、uran 其他容器、系統 (容器以外) 分色；HDD 為主機上資料目錄所在的磁碟 (workspace 在另一個磁碟時另列一條)。滑過長條看趨勢 (虛線為警示門檻)，點列在側邊欄開啟。門檻在齒輪調整。",
    aside: (s) => <SystemAside s={s} />,
    settings: (s) => <SystemSettings s={s} />,
    body: (s) => <SystemBody s={s} />,
  },
  trend: { src: "dash",
    name: "任務",
    icon: "chart",
    to: "#/tasks",
    info: "每格由下而上為完成、失敗 (紅)、送出的核准請求 (黃)，滑過看數量。失敗率達 20% 時標示。待核准的請求可直接核准或拒絕，等太久的以紅字標示 (門檻在齒輪)。",
    settings: (s) => <TrendSettings s={s} />,
    body: (s, full) => <TrendBody s={s} full={full} />,
  },
  security: { src: "dash", name: "安全事件", icon: "shield", to: "#/audit/host", info: "最近 7 天的誘餌檔、秘密掃描擋下的 GitLab 操作、WebUI 登入失敗 (主機稽核)；被拒的連線在「網路」。", body: (s, full) => <SecurityBody s={s} full={full} /> },
  agents: { src: "dash",
    name: "Agent",
    icon: "bot",
    to: "#/agents",
    info: "時間範圍內的執行時間、任務 (完成 / 失敗)、tool 次數 / 失敗、token；tool 與 token 為 hook 回報，agent 可以偽造，僅供參考。點欄位標題排序；列數在齒輪調整。",
    settings: (s) => <AgentsSettings s={s} />,
    body: (s, full) => <AgentsBody s={s} full={full} />,
  },
  repos: { src: "dash", name: "Repo", icon: "branch", to: "#/agents", info: "GitLab 專案的 bare mirror 與 agent 登記的 repo。", body: (s, full) => <ReposBody s={s} full={full} /> },
  review: { src: "dash", name: "Review 進度", icon: "checklist", to: "#/tasks", info: "agent 的 review checklist：已標記 tag 的項目 / 全部 (agent 回報，僅供參考)。", body: (s, full) => <ReviewBody s={s} full={full} /> },
  supervisor: { src: "dash", name: "Supervisor", icon: "org", to: "#/agents", info: "supervisor agent 給被監督 Agent 的建議：agent 寫的文字，只是建議，不改權限。", body: (s, full) => <SupervisorBody s={s} full={full} /> },
  gitlab: { src: "dash", name: "GitLab", icon: "gitlab", to: "#/audit/host", info: "agent 經 oberon 的 GitLab 操作 (主機稽核)：Pull 為 clone、checkout、取得討論。", body: (s, full) => <GitlabBody s={s} full={full} /> },
  network: {
    name: "網路",
    icon: "globe",
    to: "#/audit/hosts",
    info: "egress 最近 24 小時的網站紀錄 (最新 100 筆，依網域彙整)；因不在白名單而被拒的網域可按「允許」加入白名單。要啟動報表容器，不自動更新。",
    body: (s, full) => <NetworkBody s={s} full={full} />,
  },
  logs: { name: "Logs", icon: "log", to: "#/system", info: "等級依訊息中的字樣分類 (error、warn、info)；點列在側邊欄看完整訊息。", body: (s, full) => <LogsBody s={s} full={full} /> },
  quota: { src: "quota", name: "訂閱配額", icon: "clock", to: "#/settings", info: "Claude 訂閱的用量 (agent 的 statusLine 回報，僅供參考)；頂端列也有。", body: (s) => <QuotaBody s={s} /> },
  envs: { src: "sys", name: "Environment", icon: "box", to: "#/environments", info: "各 Environment 的容器與其中的 Agent、用量；點列在側邊欄開啟。", body: (s, full) => <EnvsBody s={s} full={full} /> },
  portia: { name: "Portia 套件", icon: "box", to: "#/audit/packages", info: "最近 24 小時的套件請求與拒絕 (要啟動報表容器，不自動更新)；學習模式結束後待勾選時標示。", body: () => <PortiaBody /> },
  forward: { name: "轉送", icon: "external", to: "#/environments", info: "Environment 的 port 轉送到主機的 127.0.0.1。", body: (s) => <ForwardBody s={s} /> },
  glmine: {
    name: "我的 GitLab",
    icon: "gitlab",
    to: "#/gitlab",
    info: "bot 待 Review、建立、被指派與最近 30 天被提到的 MR 與 Issue；新動態為你上次在 WebUI 開啟之後的變化。每 60 秒更新，點列在側邊欄開啟。",
    body: (s, full) => <GitLabMineBody s={s} full={full} />,
  },
  glwatch: {
    name: "追蹤",
    icon: "gitlab",
    to: "#/gitlab",
    info: "按 ☆ 追蹤的 MR 與 Issue (每人最多 200 項)：daemon 每 2 分鐘查一次新留言、push、pipeline 與狀態，看過後清除；有新動態的在前。",
    body: (s, full) => <GitLabWatchBody s={s} full={full} />,
  },
  audit: { name: "主機稽核", icon: "doc", to: "#/audit/host", info: "主機稽核的最近事件 (側邊欄為最近 1 天 50 筆)；點列看全部欄位。", body: (s, full) => <AuditBody s={s} full={full} /> },
};

/** 第一次載入 (總覽資料到達前) 的骨架：與實際 widget 相同的格線 */
function OverviewSkeleton() {
  const lines = (n: number) => Array.from({ length: n }, (_, i) => <span key={i} className="skel skel-line" aria-hidden="true" />);
  return (
    <div className="wg" aria-busy="true">
      <span className="sr-only">載入中</span>
      {[4, 4, 2, 2, 4].map((span, i) => (
        <section key={i} className={span === 4 ? "w w4 w-skel" : "w w2 w-skel"} aria-hidden="true">
          <div className="wh">
            <span className="skel skel-title" />
          </div>
          {i < 2 && <span className="skel skel-big" />}
          {lines(3)}
        </section>
      ))}
    </div>
  );
}

/** widget 標題旁的上次更新 (相對時間；停止更新時變灰) */
function Updated({ at, live }: { at: number; live: boolean }) {
  const now = useTick(10_000);
  const st = stampOf(at, Math.max(now, at), live);
  return (
    <span className={st.off ? "w-upd off" : "w-upd"} title={st.label} aria-label={st.label}>
      {st.text}
    </span>
  );
}

function Frame({
  item,
  def,
  s,
  stamp,
  editing,
  first,
  last,
  onDrag,
  onDrop,
}: {
  item: WidgetItem;
  def: WidgetDef;
  /** 資料到達的時間與是否還在自動更新 (沒有來源時省略) */
  stamp?: { at: number | null; live: boolean };
  s: Shared;
  editing: boolean;
  first: boolean;
  last: boolean;
  onDrag: (id: WidgetId | null) => void;
  onDrop: (target: WidgetId) => void;
}) {
  const [settings, setSettings] = useState(false);
  const [over, setOver] = useState(false);
  const pop = useRef<HTMLDivElement | null>(null);
  // 齒輪的浮動視窗：點外面或 Esc 關閉
  useEffect(() => {
    if (!settings) return;
    const outside = (e: MouseEvent) => {
      if (pop.current && !pop.current.contains(e.target as Node)) setSettings(false);
    };
    // Esc：先關浮動視窗 (側邊欄同時開著時不一起關)
    const esc = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape" && !e.defaultPrevented) {
        e.preventDefault();
        setSettings(false);
      }
    };
    document.addEventListener("mousedown", outside);
    document.addEventListener("keydown", esc, true);
    return () => {
      document.removeEventListener("mousedown", outside);
      document.removeEventListener("keydown", esc, true);
    };
  }, [settings]);
  const [dragged, setDragged] = useState(false);
  const cls = ["w", item.size === 4 ? "w4" : item.size === 2 ? "w2" : "", item.size !== 4 && TALL.has(item.id) ? "tall" : "", editing ? "w-edit" : "", over ? "w-over" : "", dragged ? "w-drag" : ""].filter(Boolean).join(" ");
  const drag = editing
    ? {
        draggable: true,
        onDragStart: (e: DragEvent) => {
          e.dataTransfer.effectAllowed = "move";
          e.dataTransfer.setData("text/plain", item.id);
          setDragged(true);
          onDrag(item.id);
        },
        onDragEnd: () => {
          setDragged(false);
          onDrag(null);
        },
        onDragOver: (e: DragEvent) => {
          e.preventDefault();
          setOver(true);
        },
        onDragLeave: () => setOver(false),
        onDrop: (e: DragEvent) => {
          e.preventDefault();
          setOver(false);
          onDrop(item.id);
        },
      }
    : {};
  return (
    <section className={cls} aria-label={def.name} {...drag}>
      <div className="wh">
        <Icon name={def.icon} />
        <h2>
          {/* 標題：在側邊欄看完整內容 */}
          <button type="button" className="ov-title" title={editing ? undefined : "在側邊欄開啟"} onClick={() => !editing && s.open({ kind: "widget", id: item.id })}>
            {def.name}
            <Icon name="next" size={12} />
          </button>
        </h2>
        {def.info && <InfoTip id={`w-info-${item.id}`} text={def.info} />}
        {!editing && stamp && stamp.at !== null && <Updated at={stamp.at} live={stamp.live} />}
        <span className="sp" />
        {!editing && def.aside?.(s)}
        {def.settings && (
          <span className="w-gear" ref={pop}>
            <button type="button" className="w-tb gear" aria-label={`${def.name} 設定`} aria-expanded={settings} title="設定" onClick={() => setSettings((v) => !v)}>
              <Icon name="gear" size={14} />
            </button>
            {settings && (
              <div className="w-pop" role="dialog" aria-label={`${def.name} 設定`}>
                <div className="w-pop-h">
                  <b>{def.name} 設定</b>
                  <button type="button" className="w-tb" aria-label="關閉" onClick={() => setSettings(false)}>
                    <Icon name="x" size={12} />
                  </button>
                </div>
                {def.settings(s)}
              </div>
            )}
          </span>
        )}
        {editing && (
          <span className="w-tools">
            <select aria-label={`${def.name} 大小`} value={item.size} onChange={(e) => s.setLayout(setItem(s.layout, item.id, { size: Number(e.currentTarget.value) as WidgetSize }))}>
              {([1, 2, 4] as const).map((v) => (
                <option key={v} value={v}>
                  {SIZE_LABEL[v]}
                </option>
              ))}
            </select>
            <button type="button" className="w-tb" aria-label={`${def.name} 往前`} disabled={first} onClick={() => s.setLayout(moveItem(s.layout, item.id, -1))}>
              <Icon name="up" size={14} />
            </button>
            <button type="button" className="w-tb" aria-label={`${def.name} 往後`} disabled={last} onClick={() => s.setLayout(moveItem(s.layout, item.id, 1))}>
              <Icon name="down" size={14} />
            </button>
            <button type="button" className="w-tb" aria-label={`隱藏 ${def.name}`} onClick={() => s.setLayout(setItem(s.layout, item.id, { hide: true }))}>
              <Icon name="x" size={14} />
            </button>
          </span>
        )}
      </div>
      <div className="w-body">{def.body(s, false)}</div>
    </section>
  );
}

/** 側邊欄標題列的按鈕：放大到視窗的 50% / 還原 */
function HalfToggle({ half, onToggle, onBack }: { half: boolean; onToggle: () => void; onBack: (() => void) | null }) {
  return (
    <>
      {onBack && (
        <button type="button" className="icon-btn" aria-label="返回" title="返回" onClick={onBack}>
          <Icon name="prev" />
        </button>
      )}
      <button type="button" className="icon-btn blade-half" aria-pressed={half} aria-label={half ? "還原側邊欄寬度" : "放大側邊欄到視窗的 50%"} title={half ? "還原寬度" : "放大到 50%"} onClick={onToggle}>
        <Icon name={half ? "shrink" : "expand"} />
      </button>
    </>
  );
}

/** 連結的頁名 (側邊欄的「開啟 X 頁」) */
function pageName(href: string): string {
  const p = href.replace(/^#\//, "").split(/[/?]/)[0] ?? "";
  const names: Record<string, string> = { gitlab: " GitLab ", tasks: "任務", agents: " Agent ", system: "系統", audit: "稽核紀錄", environments: " Environment ", auto: " Auto ", approvals: "核准", settings: "設定" };
  return names[p] ?? "";
}

export function Overview({ task = null }: { task?: number | null }) {
  const overview = useOverview();
  const { data, error } = overview;
  const [layout, setLayoutState] = useState<Layout>(loadLayout);
  const setLayout = (l: Layout) => {
    setLayoutState(l);
    saveLayout(l);
  };
  const [editing, setEditing] = useState(false);
  const [, setCardMin] = useCardMin();
  const [, setDoneMin] = useDoneMin();
  const [dragging, setDragging] = useState<WidgetId | null>(null);
  // 側邊欄的堆疊：從側邊欄內再開 (列、Agent、Environment) 時疊上去，可返回；從總覽開時重新開始
  const [stack, setStack] = useState<BladeTarget[]>([]);
  const target = stack.length > 0 ? stack[stack.length - 1]! : null;
  const setTarget = (t: BladeTarget | null) => setStack(t === null ? [] : [t]);
  const [half, setHalf] = useState(() => loadPref(BLADE_HALF_KEY) === "1");
  // 側邊欄一次一個：開任務時收起其他的，開其他的時離開任務；自訂模式中不開 (避免拖拉時誤開)
  // 來源由點擊的元素判斷 (Safari 點按鈕不取得焦點，不能看 document.activeElement)
  const [source, setSource] = useState<string | null>(null);
  const open = (t: BladeTarget, from?: EventTarget | null) => {
    if (editing) return;
    const el = from instanceof Element ? from : null;
    const inBlade = el?.closest(".blade") != null;
    setSource(el?.closest("section.w")?.getAttribute("aria-label") ?? null);
    setStack((p) => (inBlade && p.length > 0 ? [...p, t].slice(-10) : [t]));
    if (task !== null) go({ page: "overview" });
  };
  const back = stack.length > 1 ? () => setStack((p) => p.slice(0, -1)) : null;
  useEffect(() => {
    if (task !== null) setTarget(null);
  }, [task]);
  const visible = useMemo(() => new Set(layout.items.filter((x) => !x.hide).map((x) => x.id)), [layout]);
  const bladeWidget = target?.kind === "widget" ? target.id : null;
  const needs = (...ids: WidgetId[]) => ids.some((id) => visible.has(id) || id === bladeWidget) || target?.kind === "agent" || target?.kind === "env";
  const dash = useApi<DashboardView>(needs("system", "trend", "security", "agents", "repos", "review", "supervisor", "gitlab", "network") ? `/api/dashboard?range=${layout.range}` : null, { poll: true, keep: true, keepKey: layout.range });
  const sys = useApi<SystemView>(needs("system", "agents", "envs") ? "/api/system" : null, POLL);
  const usage = useApi<UsageView>(needs("system", "agents") ? "/api/agents/usage" : null, POLL);
  // 頂端列的配額：一律讀取
  const quota = useApi<QuotaView>("/api/quota", POLL);
  // 頂端列的狀態計數也用得到
  const board = useBoard(true, (name, from) => open({ kind: "agent", name }, from), { wait: layout.opts.waitMode, recent: layout.opts.recentMode, agent: layout.opts.boardAgent });
  const action = useAction();
  // 最後一次成功取得資料的時間 (含背景輪詢)
  const [updated, setUpdated] = useState<Date | null>(null);
  const [spin, setSpin] = useState(false);
  // 任一份資料成功更新時記下時間 (隱藏的 widget 不讀的資料不算)
  useEffect(() => {
    if (data || dash.data || sys.data || usage.data || quota.data) setUpdated(new Date());
  }, [data, dash.data, sys.data, usage.data, quota.data]);
  // 各來源的資料到達時間 (widget 的上次更新)；即時更新斷線或讀取失敗時停止更新
  const conn = useConnection();
  const arrived: Record<Src, number | null> = { overview: useArrival(data), dash: useArrival(dash.data), sys: useArrival(sys.data), quota: useArrival(quota.data) };
  const srcError: Record<Src, boolean> = { overview: error !== null, dash: dash.error !== null, sys: sys.error !== null, quota: quota.error !== null };
  const stampFor = (src: Src | undefined) => (src === undefined ? undefined : { at: arrived[src], live: !conn.offline && !srcError[src] });
  const failed = [error && "總覽", dash.error && "總覽資料", sys.error && "系統", usage.error && "用量", quota.error && "配額"].filter(Boolean) as string[];
  const refreshAll = () => {
    overview.reload();
    dash.reload();
    sys.reload();
    usage.reload();
    quota.reload();
    board.refresh();
  };

  const s: Shared = {
    range: layout.range,
    layout,
    setLayout,
    board,
    dash: dash.data,
    reloadDash: dash.reload,
    sys: sys.data,
    usage: usage.data,
    quota: quota.data,
    overview: data,
    action,
    open,
    errors: [dash.error && "總覽資料", sys.error && "系統"].filter((x): x is string => typeof x === "string"),
  };
  const shown = layout.items.filter((x) => !x.hide && (editing || !WIDGETS[x.id].empty?.(s)));
  const hidden = layout.items.filter((x) => x.hide);
  const err = action.error ?? board.error ?? error ?? dash.error;
  const nowS = Math.floor(Date.now() / 1000);
  const blade = task !== null || target !== null;
  const toggleHalf = () => {
    setHalf((h) => {
      savePref(BLADE_HALF_KEY, h ? "" : "1");
      return !h;
    });
  };
  const bladeTitle =
    target === null ? "" : target.kind === "widget" ? WIDGETS[target.id].name : target.kind === "row" ? target.title : target.kind === "status" ? (STATES.find((x) => x.key === target.key)?.label ?? "") : target.name;
  // 標題下的種類：widget、Agent、Environment；清單的列為來源 widget (堆疊中前一個) 的名稱
  const from = stack.length > 1 ? stack[stack.length - 2] : null;
  const bladeSub =
    target === null
      ? undefined
      : target.kind === "agent"
        ? "Agent"
        : target.kind === "gitlab"
          ? refLabel(target.ref)
        : target.kind === "env"
          ? "Environment"
          : target.kind === "widget"
            ? "Widget"
            : target.kind === "status"
              ? "狀態"
            : from?.kind === "widget"
              ? WIDGETS[from.id].name
              : (source ?? "詳細");
  const page =
    target?.kind === "widget"
      ? WIDGETS[target.id].to
      : target?.kind === "row"
        ? target.to
        : target?.kind === "status"
          ? target.key === "approvals"
            ? "#/approvals"
            : "#/tasks"
          : target?.kind === "gitlab"
            ? href({ page: "gitlab", query: { ...GITLAB_QUERY, kind: target.ref.kind, item: target.ref } })
            : undefined;

  return (
    <div className={["ov-split", blade ? "has-blade" : "no-blade", half ? "half" : ""].filter(Boolean).join(" ")}>
      <div className="page page-body">
        {/* 總覽不放標題列；標題只給螢幕閱讀器 */}
        <h1 className="sr-only">總覽</h1>
        {/* 清單的列 (tabIndex) 以 aria-describedby 指向這段：念出按 Enter 可開啟 */}
        <span id={ROW_HINT_ID} hidden>
          按 Enter 在側邊欄看詳細
        </span>
        <div className="ovtop">
          {board.counts && (
            <StateBar
              // 完成與失敗：時間範圍內的合計 (總覽的任務趨勢)；其餘為目前
              counts={dash.data ? { ...board.counts, done: dash.data.trend.reduce((a, b) => a + b.done, 0), failed: dash.data.trend.reduce((a, b) => a + b.failed, 0) } : board.counts}
              range={RANGE_LABEL[layout.range]}
              onOpen={(key) => open({ kind: "status", key })}
            />
          )}
          <span className="sp" />
          {quota.data && (quota.data.five_hour || quota.data.seven_day) && (
            // 整塊是一個按鈕：在側邊欄看訂閱配額
            <button type="button" className="ov-quota" aria-label="訂閱配額 (在側邊欄開啟)" onClick={() => open({ kind: "widget", id: "quota" })}>
              <QuotaRow label="5 小時" w={quota.data.five_hour} nowS={nowS} o={layout.opts} />
              <QuotaRow label="每週" w={quota.data.seven_day} nowS={nowS} o={layout.opts} />
            </button>
          )}
          <button
            type="button"
            className={spin ? "ov-refresh turning" : "ov-refresh"}
            aria-label="立即更新"
            title={updated ? `更新於 ${formatClock(updated.toISOString())}:${String(updated.getSeconds()).padStart(2, "0")}，有新資料時自動更新；點擊立即重新整理` : "點擊立即重新整理"}
            onClick={() => {
              setSpin(true);
              refreshAll();
            }}
            onAnimationEnd={() => setSpin(false)}
          >
            <Icon name="refresh" size={14} />
            <span className="num">{updated ? formatHm(updated) : "—"}</span>
          </button>
          {failed.length > 0 && <Tip tone="bad" text={`更新失敗：${failed.join("、")}`} />}
          <div className="seg" role="group" aria-label="時間範圍">
            {RANGES.map((r) => (
              <button key={r} type="button" className={layout.range === r ? "on" : undefined} aria-pressed={layout.range === r} onClick={() => setLayout({ ...layout, range: r })}>
                {RANGE_LABEL[r]}
              </button>
            ))}
          </div>
          <Btn aria-pressed={editing} onClick={() => setEditing(!editing)}>
            <Icon name="edit" size={14} /> 自訂
          </Btn>
        </div>
        {/* 第一次使用 (還沒有 Agent)：下一步的捷徑 */}
        {board.counts && board.agentNames.length === 0 && (
          <section className="ov-start" aria-label="開始使用">
            <h2>開始使用</h2>
            <a className="btn primary" href={href({ page: "agents" })}>
              <Icon name="bot" size={14} /> 新增 Agent
            </a>
            <a className="btn" href={href({ page: "settings", section: "gitlab" })}>
              <Icon name="gear" size={14} /> 設定 GitLab
            </a>
            <a className="btn" href={href({ page: "environments" })}>
              <Icon name="box" size={14} /> Environment
            </a>
          </section>
        )}
        {editing && (
          <div className="ov-editbar" role="region" aria-label="自訂總覽">
            <b>自訂中</b>
            <span className="dim">拖拉 widget 排序，或用 ↑↓；右上可調大小與隱藏</span>
            {hidden.length > 0 && <span className="dim">加回：</span>}
            {hidden.map((x) => (
              <button key={x.id} type="button" className="ov-chip" onClick={() => setLayout(setItem(layout, x.id, { hide: false }))}>
                + {WIDGETS[x.id].name}
              </button>
            ))}
            <span className="sp" />
            <Btn
              onClick={() => {
                // 版面、時間範圍、設定、卡片寬度回到預設；略過 24 小時的待處理保留
                setLayout(defaultLayout());
                setCardMin(CARD_DEFAULT);
                setDoneMin(DONE_DEFAULT);
              }}
            >
              重設為預設
            </Btn>
            <Btn primary onClick={() => setEditing(false)}>
              完成
            </Btn>
          </div>
        )}
        <MessageBar error={err} notice={action.notice ?? board.action.notice} onClose={action.error ? () => action.setError(null) : board.action.error ? () => board.action.setError(null) : undefined} />
        <LoadBar on={board.refreshing} />
        {!data && !error && <OverviewSkeleton />}
        {data && (
          <div className="wg">
            {shown.map((x, i) => (
              <Frame
                key={x.id}
                item={x}
                def={WIDGETS[x.id]}
                s={s}
                stamp={stampFor(WIDGETS[x.id].src)}
                editing={editing}
                first={i === 0}
                last={i === shown.length - 1}
                onDrag={setDragging}
                onDrop={(to) => {
                  if (dragging) setLayout(dropItem(layout, dragging, to));
                  setDragging(null);
                }}
              />
            ))}
          </div>
        )}
      </div>
      <BladeTools.Provider value={<HalfToggle half={half} onToggle={toggleHalf} onBack={back} />}>
        {task !== null && (
          <TaskPanel
            id={task}
            onClose={() => go({ page: "overview" })}
            onChanged={(msg) => {
              board.action.setNotice(msg);
              board.refresh();
            }}
          />
        )}
        {task === null && target !== null && (
          <Blade title={<Txt value={bladeTitle} />} sub={bladeSub} onClose={() => setTarget(null)}>
            {page && (
              <p className="ov-blade-go">
                <a className="btn sm pri" href={page}>
                  開啟{pageName(page)}頁 <Icon name="next" size={12} />
                </a>
              </p>
            )}
            {target.kind === "widget" && <div className="w-body">{WIDGETS[target.id].body(s, true)}</div>}
            {target.kind === "agent" && <AgentBlade s={s} name={target.name} />}
            {target.kind === "env" && <EnvBlade s={s} name={target.name} />}
            {target.kind === "row" && <RowBlade fields={target.fields} />}
            {target.kind === "status" && <StatusBlade s={s} k={target.key} />}
            {target.kind === "gitlab" && <GitLabDetail key={`${target.ref.kind}${target.ref.project}-${target.ref.iid}`} r={target.ref} />}
          </Blade>
        )}
      </BladeTools.Provider>
      {board.dialogs}
    </div>
  );
}
