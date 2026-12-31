// 系統頁：全部主機的拓樸 (docs/web/screens.md「系統」)。寬螢幕為一張圖，窄螢幕一台一張卡片，路徑在面板逐步列出

import { useEffect, useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import type { LogSource, SystemView } from "../api/types";
import { cut } from "../lib/flows";
import { formatHm } from "../lib/format";
import { hostLook, HostTag, lastSeenAt, useHosts, useMerging, useRemotes, type HostName } from "../lib/hosts";
import { containerLabel } from "../lib/labels";
import { isLogSource } from "../lib/services";
import { clean } from "../lib/text";
import { BOX_H, BOX_W, edgePath } from "../lib/topology";
import { ALL_W, bandsOf, FRAME_W, hotEdges, LEFT, netRates, nodeKey, sshEdges, waysOf, type AllEdge, type AllNode, type Band, type Rate, type Way } from "../lib/topologyAll";
import { formatBytes } from "../lib/usage";
import { useNarrow } from "../lib/viewport";
import { Icon } from "./Icon";
import { Blade, Btn, Dropdown, InfoTip } from "./ui";

/** 1 KiB/s 以下當成沒有流量 */
const perSec = (n: number): string => (n < 1024 ? "" : `${formatBytes(n)}/s`);

/** 各台每個容器的流量：伺服器約每 5 秒推送一次新的累計 */
function useRates(samples: readonly { host: HostName; sys: SystemView | null; down: boolean }[]): ReadonlyMap<string, Rate> {
  const last = useRef(new Map<HostName, { sys: SystemView; at: number }>());
  const [rates, setRates] = useState<ReadonlyMap<string, Rate>>(new Map());
  useEffect(() => {
    const now = Date.now();
    for (const { host, sys, down } of samples) {
      const old = last.current.get(host);
      if (sys === null || (old?.sys === sys && !down)) continue;
      const got = old && !down ? netRates(old.sys.containers, sys.containers, now - old.at) : new Map<string, Rate>();
      // 斷線的不留最後的流量，連上後重新算
      if (down) last.current.delete(host);
      else last.current.set(host, { sys, at: now });
      if (down && !old) continue;
      setRates((r) => new Map([...[...r].filter(([k]) => !k.startsWith(nodeKey(host, ""))), ...[...got].map(([name, v]) => [nodeKey(host, name), v] as const)]));
    }
  });
  return rates;
}

const outsOf = (b: Band): string =>
  b.nodes
    .filter((n) => n.kind === "outside")
    .map((n) => n.title)
    .join("、");
const stateOf = (b: Band, total: number): string => (b.down ? `斷線${b.nodes.length === 0 ? "" : `，資料停在 ${seenText(b.host!)}`}` : b.nodes.length === 0 ? "還沒收到資料" : `${b.running}/${total} 執行中`);
const seenText = (host: string): string => {
  const at = lastSeenAt(host);
  return at === null ? "—" : formatHm(new Date(at));
};

/** 一條路徑：寬螢幕寫成一行，窄螢幕逐步往下 */
function WayView({ way, label, at, list }: { way: Way; label: boolean; at: ReadonlyMap<string, AllNode>; list: boolean }) {
  const steps = way.steps.map((s, i) => {
    const n = at.get(s.keys[0]!)!;
    const before = i === 0 ? undefined : at.get(way.steps[i - 1]!.keys[0]!)!;
    return { ...s, n, moved: before === undefined || before.host !== n.host };
  });
  const name = (s: (typeof steps)[number]) => (
    <>
      {s.moved && <HostTag host={s.n.host} always here />}
      <b>{clean(s.n.title)}</b>
      {s.keys.length > 1 && <span className="dim">({s.keys.length} 個環境)</span>}
    </>
  );
  if (list)
    return (
      <section className="ta-way">
        {label && <p className="ta-way-h">{way.label}</p>}
        <ol>
          {steps.map((s, i) => (
            <li key={i}>
              {s.via && <span className="ta-via">↓ {s.via}</span>}
              <span className="ta-hop">{name(s)}</span>
            </li>
          ))}
        </ol>
      </section>
    );
  return (
    <p>
      {label && <span className="dim ta-strip-l">{way.label}</span>}
      {steps.map((s, i) => (
        <span key={i} className="ta-hop">
          {i > 0 && (
            <span className="dim" title={s.via}>
              →
            </span>
          )}
          {name(s)}
        </span>
      ))}
    </p>
  );
}

/** 看全部主機時的拓樸：`map` 為圖，`panel` 為窄螢幕的面板 (放在頁面旁)；不是全部時為 null */
export function useTopologyAll(on: boolean, here: SystemView | null, onLog: (host: HostName, source: LogSource) => void): { map: ReactNode; panel: ReactNode } | null {
  const arrow = useId();
  const merging = useMerging() && on;
  const hosts = useHosts();
  const remotes = useRemotes<SystemView>(merging ? "/api/system" : null);
  const narrow = useNarrow();
  // 使用者按過的依他的選擇；否則斷線的收合
  const [open, setOpen] = useState<ReadonlyMap<string, boolean>>(new Map());
  const [way, setWay] = useState("");
  const [node, setNode] = useState<string | null>(null);
  const samples = merging ? [{ host: null as HostName, sys: here, down: false }, ...hosts.map((h) => ({ host: h.name as HostName, sys: remotes.find((r) => r.host === h.name)?.data ?? null, down: h.state !== "connected" }))] : [];
  const rates = useRates(samples);
  if (!merging || here === null) return null;

  const { bands, h } = bandsOf(samples.map((s) => ({ ...s, open: open.get(s.host ?? "") ?? !s.down })));
  const total = new Map(samples.map((s) => [s.host, s.sys?.containers.length ?? 0]));
  const state = new Map(samples.flatMap((s) => (s.sys?.containers ?? []).map((c) => [nodeKey(s.host, c.name), containerLabel(c.state)] as const)));
  const at = new Map(bands.flatMap((b) => b.nodes.map((n) => [n.key, n])));
  const ways = waysOf(bands);
  const kinds = new Map(ways.map((w) => [w.id, w.label]));
  // 選的服務不在了 (容器移除、主機移除) 就當成沒選
  const picked = node !== null ? at.get(node) : undefined;
  const chosen = kinds.has(way) ? way : "";
  const shown = ways.filter((w) => (chosen !== "" ? w.id === chosen : picked !== undefined && w.steps.some((s) => s.keys.includes(picked.key))));
  const picking = chosen !== "" || picked !== undefined;
  const hot = hotEdges(shown);
  const near = new Set(shown.flatMap((w) => w.steps.flatMap((s) => s.keys)));
  if (picked) near.add(picked.key);
  const pickWay = (v: string) => (setNode(null), setWay(v));
  const pickNode = (key: string) => (setWay(""), setNode((k) => (k === key ? null : key)));
  const toggle = (b: Band) => setOpen((m) => new Map(m).set(b.host ?? "", !b.open));

  const rate = picked && rates.get(picked.key);
  const source = picked && isLogSource(picked.id) ? picked.id : null;
  const about = picked && (
    <p className="ta-about">
      {!narrow && (
        <>
          <HostTag host={picked.host} always here />
          <b>{clean(picked.title)}</b>
        </>
      )}
      <span className="dim">{clean(picked.about) || "uran 不認得這個服務，沒有說明"}</span>
      {rate && (
        <span className="num">
          收 {formatBytes(rate.rx)}/s · 送 {formatBytes(rate.tx)}/s
        </span>
      )}
      {source !== null && (
        <Btn className="sm" onClick={() => onLog(picked.host, source)}>
          看 log
        </Btn>
      )}
    </p>
  );
  const list = shown.map((w, i) => <WayView key={i} way={w} label={chosen === ""} at={at} list={narrow} />);

  const bar = (
    <div className="ta-bar">
      <Dropdown label="路徑" value={chosen} options={[{ value: "", label: "不標示" }, ...[...kinds].map(([value, label]) => ({ value, label }))]} onChange={pickWay} />
      {!narrow && (
        <>
          <Legend type="in">主機內</Legend>
          <Legend type="ssh">主機之間 (SSH)</Legend>
          <Legend type="out">對外</Legend>
          <InfoTip id="ta-help" text={"方塊上的數字是每秒收或送的流量，取較大的一個，約 5 秒更新一次。\n點一個服務，標出經過它的路徑。"} label="圖的說明" />
        </>
      )}
    </div>
  );
  if (narrow)
    return {
      map: (
        <>
          {bar}
          <Cards bands={bands} total={total} />
        </>
      ),
      panel: picking && (
        <Blade title={chosen !== "" ? kinds.get(chosen)! : clean(picked!.title)} onClose={() => pickWay("")}>
          {about}
          {list}
        </Blade>
      ),
    };
  return {
    map: (
      <>
        {bar}
        {picking && (
          <div className="ta-strip" aria-live="polite">
            {about}
            {list}
          </div>
        )}
        <div className="tp-scroll">
          <svg className={`tp ta${picking ? " picking" : ""}`} viewBox={`0 0 ${ALL_W} ${h}`} role="group" aria-label="全部主機的拓樸">
            <defs>
              <marker id={arrow} viewBox="0 0 8 8" refX="7" refY="4" markerWidth="7" markerHeight="7" markerUnits="userSpaceOnUse" orient="auto">
                <path d="M0 0L8 4L0 8z" className="tp-arrow" />
              </marker>
            </defs>
            {bands.map((b) => (
              <Frame key={b.name} b={b} total={total.get(b.host) ?? 0} onToggle={() => toggle(b)} />
            ))}
            {bands.filter((b) => b.open).flatMap((b) => b.edges.filter((e) => !e.quiet || hot.has(e.key)).map((e) => <path key={e.key} d={edgePath(at.get(e.a)!, at.get(e.b)!)} className={`tp-line ta-${e.type}${hot.has(e.key) ? " on" : ""}`} markerEnd={`url(#${arrow})`} aria-hidden="true" />))}
            {sshEdges(bands).map((e, i) => (
              <Ssh key={e.key} e={e} lane={i} from={bands[0]!} to={bands[i + 1]!} on={hot.has(e.key) || hot.has(`${e.b}>${e.a}`)} />
            ))}
            {bands.filter((b) => b.open).flatMap((b) => b.nodes.map((n) => <Box key={n.key} n={n} state={state.get(n.key)} rate={rates.get(n.key)} on={picked?.key === n.key} near={near.has(n.key)} dim={picking && !near.has(n.key)} down={b.down} onPick={() => pickNode(n.key)} />))}
          </svg>
        </div>
      </>
    ),
    panel: null,
  };
}

const Legend = ({ type, children }: { type: "in" | "ssh" | "out"; children: ReactNode }) => (
  <span className="ta-leg">
    <i className={type} aria-hidden="true" />
    {children}
  </span>
);

const onKey = (f: () => void) => (e: KeyboardEvent) => {
  if (e.key !== "Enter" && e.key !== " ") return;
  e.preventDefault();
  f();
};

/** 一台的框與標題；標題可以收合 */
function Frame({ b, total, onToggle }: { b: Band; total: number; onToggle: () => void }) {
  const empty = b.nodes.length === 0;
  const text = stateOf(b, total);
  const y = b.y + (b.open ? 0 : 9);
  const head = (
    <>
      <g transform={`translate(${LEFT + 34} ${y + 9})`} className="ta-ic">
        <Icon name={hostLook(b.host).icon} size={14} />
      </g>
      <text x={LEFT + 55} y={y + 21} className="tp-name">
        {b.name}
        <tspan dx={8} className="tp-sub ta-st">
          {text}
        </tspan>
      </text>
    </>
  );
  return (
    <g className={b.down ? "ta-off" : undefined}>
      <rect x={LEFT} y={b.y + 1} width={(b.open ? FRAME_W : ALL_W - 2) - LEFT} height={b.h - 2} rx={10} className="ta-band" />
      {empty ? (
        head
      ) : (
        <g className="ta-head" role="button" tabIndex={0} aria-expanded={b.open} aria-label={`${b.name}，${text}`} onClick={onToggle} onKeyDown={onKey(onToggle)}>
          <rect x={LEFT + 6} y={y + 4} width={BOX_W * 2} height={24} rx={4} className="ta-hit" />
          <path transform={`translate(${LEFT + 14} ${y + 9})`} className="ta-ch" d={b.open ? "M2 5l5 5 5-5" : "M5 2l5 5-5 5"} />
          {head}
        </g>
      )}
      {!empty && (
        <text x={ALL_W - 14} y={y + 21} textAnchor="end" className="tp-sub">
          {b.open ? `從 ${b.name} 出去` : `對外：${outsOf(b)}`}
        </text>
      )}
    </g>
  );
}

/** manager 的 core 經 SSH 連到另一台：走框左邊，每台各一條 */
function Ssh({ e, lane, from, to, on }: { e: AllEdge; lane: number; from: Band; to: Band; on: boolean }) {
  const core = (b: Band) => (b.open ? b.nodes.find((n) => n.id === "core") : undefined);
  const [a, z] = [core(from), core(to)];
  const x = Math.max(8, 36 - lane * 14);
  const mid = (b: Band, n: AllNode | undefined) => (n ? n.y + BOX_H / 2 : b.y + b.h / 2);
  const d = `M${a?.x ?? LEFT} ${mid(from, a)}H${x}V${mid(to, z)}H${z?.x ?? LEFT}`;
  const text = e.down ? "SSH 斷線" : "SSH 已連上";
  return (
    <g className={on ? "ta-ssh-g on" : "ta-ssh-g"}>
      <path d={d} className={`tp-line ta-ssh${on ? " on" : ""}${e.down ? " bad" : ""}`} aria-hidden="true" />
      {!e.down && <path d={d} className="ta-core" aria-hidden="true" />}
      <g transform={`translate(${x} ${to.y - 13})`} className={e.down ? "ta-pill bad" : "ta-pill"}>
        <rect x={-8} y={-11} width={74} height={22} rx={11} />
        <text x={2} y={4}>
          {text}
        </text>
      </g>
    </g>
  );
}

function Box({ n, state, rate, on, near, dim, down, onPick }: { n: AllNode; state: ReturnType<typeof containerLabel> | undefined; rate: Rate | undefined; on: boolean; near: boolean; dim: boolean; down: boolean; onPick: () => void }) {
  const flow = rate ? perSec(Math.max(rate.rx, rate.tx)) : "";
  return (
    <g
      className={["tp-node", n.kind, on ? "on" : "", near ? "near" : "", dim ? "ta-dim" : "", down ? "ta-off" : ""].filter(Boolean).join(" ")}
      role="button"
      tabIndex={0}
      aria-pressed={on}
      aria-label={[n.host ?? "manager", clean(n.title), clean(n.sub), state?.text, flow].filter(Boolean).join("，")}
      onClick={onPick}
      onKeyDown={onKey(onPick)}
    >
      <title>{clean(n.kind === "container" ? n.id : n.about)}</title>
      <rect x={n.x} y={n.y} width={BOX_W} height={BOX_H} rx={6} className="tp-box" />
      <text x={n.x + 10} y={n.y + 19} className="tp-name">
        {cut(clean(n.title), 16)}
      </text>
      <text x={n.x + 10} y={n.y + 36} className="tp-sub">
        {cut(clean(n.sub), flow ? 11 : 20)}
      </text>
      {flow && (
        <text x={n.x + BOX_W - 8} y={n.y + 36} textAnchor="end" className="tp-sub ta-rate">
          {flow}
        </text>
      )}
      {state && <circle cx={n.x + BOX_W - 13} cy={n.y + 14} r={4} className={`tp-dot ${state.tone}`} />}
    </g>
  );
}

/** 窄螢幕：一台一張，中間是 SSH */
function Cards({ bands, total }: { bands: readonly Band[]; total: ReadonlyMap<HostName, number> }) {
  return (
    <ul className="ta-cards">
      {bands.map((b) => (
        <li key={b.name}>
          {b.host !== null && <div className={b.down ? "ta-link bad" : "ta-link"}>{b.down ? "SSH 斷線" : "SSH 已連上"}</div>}
          <section className={b.down ? "ta-card off" : "ta-card"} aria-label={b.name}>
            <p className="ta-card-h">
              <Icon name={hostLook(b.host).icon} size={14} />
              <b>{b.name}</b>
              <span className="dim">{stateOf(b, total.get(b.host) ?? 0)}</span>
            </p>
            {b.nodes.length > 0 && <p className="dim ta-card-o">對外：{outsOf(b)}</p>}
          </section>
        </li>
      ))}
    </ul>
  );
}
