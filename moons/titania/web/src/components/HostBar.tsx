// 加入的主機 (docs/hosts.md)：選看哪一台 (HostPick，在篩選列、標題旁或新增對話的輸入框)。沒有加入主機時不顯示。連線狀態在頂列 (HostStatus)。

import { createContext, useContext } from "react";
import { HERE, hostLook, ONLY_HERE, useHosts, useLeader, usePick } from "../lib/hosts";
import { downTip, lampOf, useHostTick } from "../lib/hostStatus";
import { go, mergedAudit, mergedPage, type Page, type Route } from "../lib/router";
import { stayHere } from "../lib/startAgent";
import { clean } from "../lib/text";
import { useWide } from "../lib/viewport";
import { Icon } from "./Icon";
import { BadMark, type SelectOption } from "./Select";
import { Dropdown, InfoTip, Tip } from "./ui";

/** 內容是設定的頁：其他主機的只能看 */
export const VIEW_ONLY: ReadonlySet<Page> = new Set(["agents", "agent", "environments", "environment", "settings", "claudeFile"]);

/** 換一台時的頁：網址指定了某個項目時，另一台不一定有，回到它的清單 */
export function routeOn(route: Route, host: string | null): Route {
  switch (route.page) {
    case "agent":
    case "remoteChat":
      return { page: "agents", host };
    case "environment":
      return { page: "environments", host };
    case "claudeFile":
      return { page: "settings", section: "claude", host };
    case "flows":
      return { page: "flows", open: null, host };
    case "newChat":
      return { page: "newChat", agent: null, host };
    default:
      return { ...route, host };
  }
}

/** 這一頁看的是哪一台：空字串為全部。`fixed`：單一對話、遠端控制的內容屬於固定的一台，不能換 */
function useShownHost(route: Route) {
  const [pick, setPick] = usePick();
  const merged = mergedPage(route);
  const fixed = (route.page === "chats" && route.id !== null) || route.page === "remoteChat";
  return { merged, fixed, now: merged ? pick : (route.host ?? ONLY_HERE), setPick };
}

/** 這台電腦的設定跟著別台：到那台改 */
function Leader({ name }: { name: string }) {
  return (
    <span className="host-note">
      <Icon name="eye" size={14} />
      設定跟著 {name === "" ? "另一台電腦" : clean(name)}
      <InfoTip id="host-leader" text={`請到 ${name === "" ? "被跟著的電腦" : clean(name)} 改，這裡會跟著改。\n${OWN}\n不想再跟著時，在這台電腦執行加入時的 uran host allow，不加 --follow。`} label="設定跟著另一台的說明" />
    </span>
  );
}

const OWN = "可以在這裡改的只有每台不同的：記憶體、CPU、容器引擎、workspace、GitLab 與 GitHub 的連線、WebUI 的登入、新增對話時先選的 Agent，以及 Secret 與金鑰的值。";

/** 展開成並排按鈕時，名稱最長的字數 */
const NAME_MAX = 16;

/** 只加入一台 (選項最多三個)、名稱不長、視窗夠寬時並排，一眼看到全部；其他情況與輸入框裡用下拉 */
export const spreadHosts = (names: readonly string[], wide: boolean, at: "filter" | "title" | "composer"): boolean => wide && at !== "composer" && names.length === 1 && names[0]!.length <= NAME_MAX;

const PickRoute = createContext<Route>({ page: "overview" });
/** 目前的頁：HostPick 放在各頁裡，由它知道選了之後要到哪裡 */
export const PickRouteProvider = PickRoute.Provider;

/** 可以看全部、但選單放在標題旁的頁 (沒有篩選列，或換分頁時位置要一樣) */
const TITLE_PAGES: ReadonlySet<Page> = new Set(["usage", "audit", "schedules", "artifacts", "system"]);

/** `at`：filter 為合在一起的清單 (放在篩選列)，title 為一次看一台的頁 (標題旁)，composer 為新增對話的輸入框 */
export function HostPick({ at }: { at: "filter" | "title" | "composer" }) {
  const route = useContext(PickRoute);
  const hosts = useHosts();
  const { merged, fixed, now, setPick } = useShownHost(route);
  const leader = useLeader();
  const wide = useWide();
  const time = useHostTick(hosts);
  const inTitle = !merged || TITLE_PAGES.has(route.page);
  if (inTitle !== (at !== "filter")) return null;
  const settings = !merged && VIEW_ONLY.has(route.page);
  const led = settings && !route.host && leader !== null ? <Leader name={leader} /> : null;
  if (hosts.length === 0) return led;
  if (fixed) return null;
  const there = settings ? hosts.find((h) => h.name === route.host && h.state === "connected") : undefined;
  // 由某個項目連到的稽核只看它那一台，也可以改看全部
  const linked = !merged && route.page === "audit" && mergedAudit(route.tab);
  const choose = (v: string) => {
    if (linked) {
      setPick(v);
      go({ ...route, q: "", host: null });
      return;
    }
    if (merged) {
      setPick(v);
      if (route.page === "overview" && (route.task ?? null) !== null) go({ page: "overview" });
      if (route.page === "tasks" && route.id !== null) go({ ...route, id: null });
      return;
    }
    setPick(v === ONLY_HERE ? "" : v);
    if (route.page === "newChat" && v === ONLY_HERE) stayHere();
    go(routeOn(route, v === ONLY_HERE ? null : v));
  };
  const items: SelectOption<string>[] = [...(merged || linked ? [{ value: "", label: "全部" }] : []), { value: ONLY_HERE, label: HERE, ...hostLook(null) }, ...hosts.map((h) => ({ ...hostLook(h.name), value: h.name, label: h.name, bad: lampOf(h, time) === "off" ? downTip(h, time) : undefined }))];
  const bad = items.find((o) => o.value === now)?.bad;
  return (
    <>
      <span className={`host-pick host-pick-${at}`}>
        {spreadHosts(hosts.map((h) => h.name), wide, at) ? (
          <span className="seg host-seg" role="group" aria-label="主機">
            {items.map((o) => (
              <button key={o.value} type="button" className={[o.value === now ? "on" : "", o.bad ? "host-down" : ""].filter(Boolean).join(" ") || undefined} aria-pressed={o.value === now} title={o.bad ? undefined : o.note} data-tip={o.bad} onClick={() => choose(o.value)}>
                {o.icon && <Icon name={o.icon} size={14} />}
                {o.label}
                {o.bad && <BadMark text={o.bad} />}
              </button>
            ))}
          </span>
        ) : (
          <>
            <Dropdown label="主機" value={now} options={items} onChange={choose} />
            {bad && <Tip tone="bad" text={bad} />}
          </>
        )}
      </span>
      {led}
      {there && (
        <span className="host-note">
          <Icon name="eye" size={14} />
          {there.follow ? `設定跟著 ${HERE}` : "設定只能看"}
          <InfoTip id="host-readonly" text={there.follow ? `改 ${HERE} 的，${there.name} 會跟著改。\n${OWN}` : `要讓它跟著 ${HERE}，在 ${there.name} 的終端機再執行一次加入時的 uran host allow，後面加上 --follow。`} label="設定的說明" />
        </span>
      )}
    </>
  );
}
