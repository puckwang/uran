// 頂列的搜尋 (docs/web/screens.md#搜尋)：把各清單的資料變成同一種結果、比對與排序。
// 新增一種結果：加一個 SearchKind、一個產生 Hit 的函式，並在 components/Search.tsx 讀它的清單。

import type { AgentView, ArtifactView, ChatView, EnvironmentView, FlowBrief, TaskView } from "../api/types";
import { KIND_LABEL } from "./artifact";
import { sectionShown, type Feature } from "./features";
import type { IconName } from "../components/Icon";
import type { OnHost } from "./hostScope";
import { relTime } from "./format";
import { chatLabel } from "./labels";
import { chatRoute, type Route } from "./router";
import { FORMS, HELP, rowsOf, SECTION_NAMES, type FormSection } from "./settings";
import { phaseLabel } from "./taskPhase";
import { clean } from "./text";

/** 結果的種類；同分時依這個順序 */
export const KINDS = [
  { kind: "chat", label: "對話" },
  { kind: "task", label: "任務" },
  { kind: "agent", label: "Agent" },
  { kind: "artifact", label: "Artifacts" },
  { kind: "flow", label: "流程" },
  { kind: "env", label: "環境" },
  { kind: "page", label: "頁面" },
  { kind: "setting", label: "設定" },
] as const;
export type SearchKind = (typeof KINDS)[number]["kind"];

export interface Hit {
  kind: SearchKind;
  key: string;
  title: string;
  /** 標題旁的小字；也會比對 */
  sub: string;
  route: Route;
  host?: string;
  /** 顯示 Agent 的頭像，或這個圖示；都沒有時用種類的圖示 */
  agent?: string;
  icon?: IconName;
  /** 另外比對、不顯示的字 (例如設定的說明)；排在最後 */
  more?: string;
  /** 已結束、已封存的排在同分的後面 */
  over?: boolean;
  /** Artifact 的 id：在 Modal 打開，`route` 是在新分頁開啟時的清單 */
  artifact?: string;
  /** `#12`：只在打這個編號時比對 */
  no?: number;
}

const at = (x: { host?: string }) => (x.host === undefined ? {} : { host: x.host });
const on = (x: { host?: string }) => ({ host: x.host ?? null });
const line = (...parts: (string | null | undefined)[]) => parts.filter(Boolean).join(" · ");

export const chatHits = (list: readonly OnHost<ChatView>[], now = Date.now()): Hit[] =>
  list.map((c) => ({ kind: "chat", key: `chat ${c.host ?? ""} ${c.id}`, title: clean(c.title), sub: line(clean(c.agent), chatLabel(c.state).text, relTime(c.updated_ms, now).text), route: { ...on(c), ...chatRoute({ id: c.id }) }, agent: c.agent, over: c.state === "closed", ...at(c) }));

/** phase：同 `useTaskPhase` */
export const taskHits = (list: readonly OnHost<TaskView>[], phase: (t: OnHost<TaskView>) => string | undefined = () => undefined): Hit[] =>
  list.map((t) => ({ kind: "task", key: `task ${t.host ?? ""} ${t.id}`, title: clean(t.title), sub: line(`#${t.id}`, phaseLabel(t.status, phase(t)).text, clean(t.agent ?? "")), route: { page: "tasks", id: t.id, ...on(t) }, no: t.id, over: t.status === "done" || t.status === "cancelled" || t.status === "failed", ...at(t) }));

/** 同一筆只留第一次出現的 */
export const uniqueHits = (hits: readonly Hit[]): Hit[] => {
  const seen = new Set<string>();
  return hits.filter((h) => !seen.has(h.key) && seen.add(h.key));
};

/** 已從設定移除的沒有自己的頁 */
export const agentHits = (list: readonly OnHost<AgentView>[]): Hit[] =>
  list.filter((a) => a.configured).map((a) => ({ kind: "agent", key: `agent ${a.host ?? ""} ${a.name}`, title: clean(a.name), sub: `環境 ${clean(a.environment)}`, route: { page: "agent", name: a.name, ...on(a) }, agent: a.name, ...at(a) }));

/** 也以檔名與做出它的對話找 */
export const artifactHits = (list: readonly OnHost<ArtifactView>[], now = Date.now()): Hit[] =>
  list.map((a) => ({ kind: "artifact", key: `artifact ${a.host ?? ""} ${a.id}`, title: clean(a.title), sub: line(a.waiting ? "等你選" : null, KIND_LABEL[a.kind], clean(a.agent), relTime(a.updated_ms, now).text), route: { page: "artifacts", ...on(a) }, artifact: a.id, icon: a.kind === "image" ? "palette" : "doc", more: `${clean(a.name)} ${clean(a.chat_title)}`, ...at(a) }));

export const flowHits = (list: readonly OnHost<FlowBrief>[]): Hit[] =>
  list.map((f) => ({ kind: "flow", key: `flow ${f.host ?? ""} ${f.id}`, title: clean(f.name), sub: `${f.steps} 步`, route: { page: "flows", open: { kind: "flow", id: f.id }, ...on(f) }, ...at(f) }));

export const envHits = (list: readonly OnHost<EnvironmentView>[]): Hit[] =>
  list.map((e) => ({ kind: "env", key: `env ${e.host ?? ""} ${e.name}`, title: clean(e.name), sub: e.agents.length === 0 ? "" : e.agents.map(clean).join("、"), route: { page: "environment", name: e.name, ...on(e) }, ...at(e) }));

/** 設定的各頁，與表單中的每一項；功能關著的不列 (同設定的選單)。只有名稱與說明，沒有目前的值 */
export function settingHits(feature: (f: Feature) => boolean, host: string | null): Hit[] {
  return SECTION_NAMES.filter((s) => sectionShown(s.id, "", feature)).flatMap((s): Hit[] => {
    const page = s.id === "gitlab-mr" || s.id === "gitlab-push" ? `GitLab › ${s.label}` : s.label;
    const groups = Object.hasOwn(FORMS, s.id) ? FORMS[s.id as FormSection].filter((g) => g.feature === undefined || feature(g.feature)) : [];
    return [
      { kind: "setting", key: `section ${s.id}`, title: page, sub: "設定", route: { page: "settings", section: s.id, host } },
      ...groups.flatMap((g) =>
        rowsOf([g]).map(
          (r): Hit => ({ kind: "setting", key: `setting ${s.id} ${r.key}`, title: r.label, sub: g.title === s.label ? page : `${page} › ${g.title}`, route: { page: "settings", section: s.id, key: r.key, host }, more: `${r.key} ${HELP[r.key] ?? ""}` }),
        ),
      ),
    ];
  });
}

const words = (q: string): string[] => q.toLowerCase().split(/\s+/).filter(Boolean);

/** 送給伺服器篩選任務的字：伺服器只認一段連續的文字，所以送最長的一個；其他的在畫面上比對。`#12` 不送 */
export const serverWord = (q: string): string => (/^\s*#\d+\s*$/.test(q) ? "" : words(q).reduce((a, w) => (w.length > a.length ? w : a), ""));

/** 符合的程度 (越大越前面)；每個字都要找得到，否則為 null */
export function score(h: Hit, q: string): number | null {
  const no = /^\s*#(\d+)\s*$/.exec(q);
  if (no) return h.no === Number(no[1]) ? 5 : null;
  const list = words(q);
  const whole = list.join(" ");
  const title = h.title.toLowerCase();
  if (title === whole) return 5;
  if (title.startsWith(whole)) return 4;
  if (title.includes(whole)) return 3;
  const seen = `${title} ${h.sub.toLowerCase()}`;
  if (list.every((w) => title.includes(w))) return 2;
  if (list.every((w) => seen.includes(w))) return 1;
  return h.more !== undefined && list.every((w) => seen.includes(w) || h.more!.toLowerCase().includes(w)) ? 0 : null;
}

export interface Found {
  kind: SearchKind;
  label: string;
  hits: Hit[];
  /** 還沒列出的筆數 */
  rest: number;
}

/** 每種先列幾筆 */
export const FIRST = 5;

/** 組的先後：標題完全相同、標題含有、小字、說明。標題裡的位置不影響，否則常用的對話會排到設定後面 */
const rank = (s: number): number => (s === 5 ? 3 : Math.min(s, 2));

/** 依種類分組：最符合的那一組在前 (`rank`)，組內依符合程度，再依原本的順序 (最近的在前)。`all`：全部列出的種類 */
export function find(hits: readonly Hit[], q: string, all: ReadonlySet<SearchKind> = new Set()): Found[] {
  const got = hits.flatMap((h) => {
    const s = score(h, q);
    return s === null ? [] : [{ h, s }];
  });
  return KINDS.flatMap(({ kind, label }) => {
    const list = got.filter((x) => x.h.kind === kind).sort((a, b) => b.s - a.s || Number(a.h.over ?? false) - Number(b.h.over ?? false));
    if (list.length === 0) return [];
    const shown = all.has(kind) ? list : list.slice(0, FIRST);
    return [{ best: rank(list[0]!.s), kind, label, hits: shown.map((x) => x.h), rest: list.length - shown.length }];
  })
    .sort((a, b) => b.best - a.best)
    .map(({ best: _, ...g }) => g);
}

/** 還沒打字時：最近的對話與各頁 */
export const suggested = (chats: readonly Hit[], pages: readonly Hit[]): Found[] =>
  [
    { kind: "chat" as const, label: "最近的對話", hits: chats.filter((h) => !h.over).slice(0, FIRST), rest: 0 },
    { kind: "page" as const, label: "頁面", hits: [...pages], rest: 0 },
  ].filter((g) => g.hits.length > 0);
