// 加入的主機 (docs/hosts.md)：頁面上方選看哪一台 (HostBar)，與連不上時頂端的橫幅 (HostsDown)。沒有加入主機時不顯示。

import type { HostView } from "../api/types";
import { errorText } from "../lib/coreText";
import { formatHm } from "../lib/format";
import { HERE, lastSeenAt, ONLY_HERE, useHosts, useLeader, usePick } from "../lib/hosts";
import { go, mergedPage, type Page, type Route } from "../lib/router";
import { useTick } from "../lib/stamp";
import { stayHere } from "../lib/startAgent";
import { clean } from "../lib/text";
import { useNarrow } from "../lib/viewport";
import { Icon } from "./Icon";
import { Dropdown, InfoTip, Txt } from "./ui";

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
    case "lobby":
      return { page: "lobby", closed: route.closed, host };
    case "flows":
      return { page: "flows", open: null, host };
    case "newChat":
      return { page: "newChat", agent: null, host };
    default:
      return { ...route, host };
  }
}

/** 連不上的原因 */
export function downText(h: HostView): string {
  switch (h.state) {
    case "version":
      return `${h.name} 的 uran 是 ${clean(h.uran ?? "其他版本")}，和這台不同`;
    case "connecting":
      return `正在連 ${h.name}`;
    default:
      return `連不上 ${h.name}`;
  }
}

const HELP: Partial<Record<HostView["state"], string>> = { version: "兩邊更新到同一版後會自動連上：在兩台各執行 uran update。" };

function Down({ h }: { h: HostView }) {
  // 最後收到的時間會隨著重連改變
  useTick(10_000);
  const at = lastSeenAt(h.name);
  const help = HELP[h.state] ?? (h.why ? `${errorText(h.why) ?? clean(h.why)}\n會自動重試。` : null);
  return (
    <span className="host-down">
      <Icon name={h.state === "connecting" ? "refresh" : "alert"} size={14} />
      <span>
        <Txt value={downText(h)} />
        {at !== null && `，資料停在 ${formatHm(new Date(at))}`}
      </span>
      {help !== null && <InfoTip id={`host-down-${h.name}`} text={help} label={`${h.name} 的連線說明`} />}
    </span>
  );
}

/** 這一頁看的是哪一台：空字串為全部。`fixed`：單一對話、遠端控制的內容屬於固定的一台，不能換 */
function useShownHost(route: Route) {
  const [pick, setPick] = usePick();
  const merged = mergedPage(route);
  const fixed = (route.page === "chats" && route.id !== null) || route.page === "remoteChat";
  return { merged, fixed, now: merged ? pick : (route.host ?? ONLY_HERE), setPick };
}

/** 看的主機連不上：頂端的橫幅，樣式與位置同「與 uran 失去連線」 */
export function HostsDown({ route }: { route: Route }) {
  const hosts = useHosts();
  const { now } = useShownHost(route);
  const down = hosts.filter((h) => h.state !== "connected" && (now === "" || h.name === now));
  if (down.length === 0) return null;
  return (
    <div className="offline hosts-down" role="status">
      {down.map((h) => (
        <Down key={h.name} h={h} />
      ))}
    </div>
  );
}

/** 這台電腦的設定跟著別台：到那台改 */
function Leader({ name }: { name: string }) {
  return (
    <span className="host-note">
      <Icon name="eye" size={14} />
      這台的設定跟著 {name === "" ? "另一台電腦" : clean(name)}
      <InfoTip id="host-leader" text={`請到那台改，這台會跟著改。\n${OWN}\n不想再跟著時，在這台執行加入時的 uran host allow，不加 --follow。`} label="設定跟著另一台的說明" />
    </span>
  );
}

const OWN = "可以在這裡改的只有每台不同的：記憶體、CPU、容器引擎、workspace、GitLab 與 GitHub 的連線、WebUI 的登入、新增對話時先選的 Agent。";

export function HostBar({ route }: { route: Route }) {
  const hosts = useHosts();
  const { merged, fixed, now, setPick } = useShownHost(route);
  const leader = useLeader();
  const narrow = useNarrow();
  const settings = !merged && VIEW_ONLY.has(route.page);
  const led = settings && !route.host && leader !== null ? <Leader name={leader} /> : null;
  if (hosts.length === 0) return led && <div className="host-bar">{led}</div>;
  if (fixed) return null;
  // 連不上時由頂端的橫幅說明原因
  const there = settings ? hosts.find((h) => h.name === route.host && h.state === "connected") : undefined;
  const choose = (v: string) => {
    if (merged) {
      setPick(v);
      // 開著的任務屬於某一台：換一台時關閉
      if (route.page === "overview" && (route.task ?? null) !== null) go({ page: "overview" });
      if (route.page === "tasks" && route.id !== null) go({ ...route, id: null });
      return;
    }
    // 在各台分開的頁換一台：總覽等合在一起的頁跟著看那一台；回到這台電腦時恢復全部
    setPick(v === ONLY_HERE ? "" : v);
    if (route.page === "newChat" && v === ONLY_HERE) stayHere();
    go(routeOn(route, v === ONLY_HERE ? null : v));
  };
  const items = [...(merged ? [{ v: "", label: "全部", h: null }] : []), { v: ONLY_HERE, label: HERE, h: null }, ...hosts.map((h) => ({ v: h.name, label: h.name, h }))];
  return (
    <div className="host-bar">
      {narrow ? (
        <Dropdown label="主機" value={now} options={items.map(({ v, label }) => ({ value: v, label }))} onChange={choose} />
      ) : (
        <div className="seg host-seg" role="group" aria-label="主機">
          {items.map(({ v, label, h }) => (
            <button key={v} type="button" className={[v === now ? "on" : "", h && h.state !== "connected" ? "off" : ""].filter(Boolean).join(" ") || undefined} aria-pressed={v === now} title={h ? `${clean(h.destination)}${h.state === "connected" ? "" : `，${downText(h)}`}` : undefined} onClick={() => choose(v)}>
              {h && h.state !== "connected" && <Icon name="alert" size={12} />}
              {label}
            </button>
          ))}
        </div>
      )}
      {led}
      {there && (
        <span className="host-note">
          <Icon name="eye" size={14} />
          {there.follow ? `${there.name} 的設定跟著這台電腦` : `${there.name} 的設定只能看`}
          <InfoTip id="host-readonly" text={there.follow ? `改這台電腦的，${there.name} 會跟著改。\n${OWN}` : `要讓它跟著這台電腦，在 ${there.name} 的終端機再執行一次加入時的 uran host allow，後面加上 --follow。`} label="設定的說明" />
        </span>
      )}
    </div>
  );
}
