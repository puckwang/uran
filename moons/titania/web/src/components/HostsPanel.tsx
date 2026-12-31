// 系統頁的「其他主機」：加入的主機與連線狀態 (docs/hosts.md)。加入、移除與連線的設定在「設定 → 主機連線」

import type { FollowExtra, FollowView, HostView, ServerView } from "../api/types";
import { errorText } from "../lib/coreText";
import { HERE, apiOn, useHosts } from "../lib/hosts";
import { hashOn, href } from "../lib/router";
import { clean } from "../lib/text";
import { formatMs } from "../lib/format";
import { useAction, useApi } from "../lib/useApi";
import { Blade, Btn, Dot, InfoTip, MessageBar, Txt, When, type Tone } from "./ui";

const STATE: Record<HostView["state"], { tone: Tone; text: string }> = {
  connected: { tone: "ok", text: "已連線" },
  connecting: { tone: "run", text: "連線中" },
  version: { tone: "warn", text: "版本不同" },
  failed: { tone: "bad", text: "連不上" },
};

const KIND: Record<FollowExtra["kind"], string> = { domain: "網域", npm: "npm", nuget: "NuGet", pypi: "PyPI", forward: "永久轉送", component: "環境元件" };

/** 缺的 Secret 與金鑰，與那一台填它的頁面 */
function fillWith(m: NonNullable<FollowView["missing"]>[number]): { what: string; to: string } {
  switch (m.kind) {
    case "env_secret":
      return { what: `${m.environment} 的 Secret ${m.name}`, to: `#/environments/${m.environment}?section=secrets` };
    case "env_secret_file":
      return { what: `${m.environment} 的檔案 ${m.name}`, to: `#/environments/${m.environment}?section=secrets` };
    case "registry":
      return { what: `registry 的憑證 ${m.name}`, to: "#/settings/registries" };
    case "ssh":
      return { what: `SSH key ${m.name}`, to: `#/environments/${m.environment ?? "default"}?section=ssh` };
  }
}

/** 設定跟著這台電腦的主機：進度、還缺的 Secret、另外允許的 */
function Following({ host, f }: { host: string; f: FollowView }) {
  const act = useAction();
  const text = (s: string) => clean(errorText(s) ?? s);
  const now = f.problem ? { tone: "bad" as const, text: "設定沒有套用" } : !f.done ? { tone: "run" as const, text: "正在套用設定" } : f.restart ? { tone: "run" as const, text: "設定等重啟後生效" } : { tone: "ok" as const, text: "設定跟著 manager" };
  const drop = (x: FollowExtra) => void act.run(() => apiOn(host)("/api/follow/drop", { method: "POST", body: { ...x } }), `已移除 ${clean(x.value)}`);
  return (
    <div className="hosts-follow">
      <Dot tone={now.tone}>{now.text}</Dot>
      {f.problem && <span>{text(f.problem)}。會自動再試</span>}
      {(f.waiting ?? []).map((w) => (
        <span key={w}>{text(w)}</span>
      ))}
      {(f.missing ?? []).length > 0 && (
        <>
          <span className="c-warn">
            還缺 {f.missing!.length} 個 Secret 或金鑰
            <InfoTip id={`missing-${host}`} text="Secret 與金鑰不會跟著複製。填過的值讀不回來，要再填一次。" label="缺少的說明" />
          </span>
          <ul>
            {f.missing!.map((m) => {
              const { what, to } = fillWith(m);
              return (
                <li key={what} className="hosts-extra">
                  <span>{clean(what)}</span>
                  <a href={hashOn(host, to)} aria-label={`填入 ${host} 的 ${clean(m.name)}`}>
                    填入
                  </a>
                </li>
              );
            })}
          </ul>
        </>
      )}
      {f.encrypted === false && (
        <span className="dim">
          Secret 沒有加密存放
          <InfoTip id={`plain-${host}`} text={`${host} 的 Secret 以明文存在硬碟。要加密，在 manager 的終端機執行：\nuran encrypt on --host ${host}`} label="加密的方法" />
        </span>
      )}
      {(f.extras ?? []).length > 0 && (
        <>
          <span>
            只在 {host} 允許的
            <InfoTip id={`extras-${host}`} text="核准它的 Agent 時加入的。要每台都有，請加到 manager 的設定。" label="另外允許的說明" />
          </span>
          <ul>
            {f.extras!.map((x) => (
              <li key={`${x.environment ?? ""} ${x.kind} ${x.value}`} className="hosts-extra">
                <span>
                  {KIND[x.kind]} <Txt className="mono" value={x.value} />
                  {x.environment && <span className="dim"> · {clean(x.environment)}</span>}
                </span>
                <Btn className="sm" busy={act.busy} aria-label={`移除 ${clean(x.value)}`} onClick={() => drop(x)}>
                  移除
                </Btn>
              </li>
            ))}
          </ul>
        </>
      )}
      {(f.kept ?? []).length > 0 && (
        <span className="dim">
          只在 {host}：{f.kept!.map(clean).join("、")}
        </span>
      )}
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
    </div>
  );
}

/** 對外網路經這台的主機：還連不到的與另外允許的 */
function Outbound({ h, allowed }: { h: HostView; allowed: string[] }) {
  const act = useAction();
  const outside = h.follow?.outside ?? [];
  const set = (value: string, allow: boolean) => void act.run(() => apiOn(null)("/api/hosts/egress", { method: "POST", body: { host: h.name, value, allow } }), `${allow ? "已允許" : "已移除"} ${clean(value)}`);
  const row = (value: string, allow: boolean) => (
    <li key={value} className="hosts-extra">
      <Txt className="mono" value={value} />
      <Btn className="sm" busy={act.busy} aria-label={`${allow ? "允許" : "移除"} ${h.name} 連 ${clean(value)}`} onClick={() => set(value, allow)}>
        {allow ? "允許" : "移除"}
      </Btn>
    </li>
  );
  return (
    <div className="hosts-follow">
      <span className="dim">
        對外網路經 {HERE}
        <InfoTip id={`egress-${h.name}`} text={`${h.name} 只能連 ${HERE} 白名單有的網站，包括公司內網。${HERE} 關機或休眠時連不出去。\n關閉：uran host egress ${h.name} --off`} label="對外網路的說明" />
      </span>
      {outside.length > 0 && (
        <>
          <span className="c-warn">
            {outside.length} 個網站還連不到
            <InfoTip id={`outside-${h.name}`} text={`${h.name} 自己允許或設定用到，但 ${HERE} 的白名單沒有。\n允許後只有 ${h.name} 能連；要每台都能連，請加到 ${HERE} 的白名單。`} label="連不到的說明" />
          </span>
          <ul>{outside.map((v) => row(v, true))}</ul>
        </>
      )}
      {allowed.length > 0 && (
        <>
          <span>只有 {h.name} 能連的</span>
          <ul>{allowed.map((v) => row(v, false))}</ul>
        </>
      )}
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
    </div>
  );
}

/** Agent 分享給其他主機連的 server */
function Servers() {
  const { data, reload } = useApi<ServerView[]>("/api/hosts/servers", { poll: true, keep: true });
  const act = useAction();
  if (!data || (data.length === 0 && !act.error && !act.notice)) return null;
  const stop = (s: ServerView) => void act.run(() => apiOn(null)("/api/hosts/servers/stop", { method: "POST", body: { id: s.id } }), "已停止分享").then(reload);
  return (
    <>
      <h3 className="hosts-h">
        分享中的 server
        <InfoTip id="hosts-servers" text="Agent 讓另一台主機的 Agent 連到它容器內的 server。時間到會自動停止。" label="分享中的 server 的說明" />
      </h3>
      <ul className="hosts-list hosts-servers">
        {data.map((s) => (
          <li key={s.id} className="hosts-extra">
            <span>
              {clean(s.from)} 的 port {s.port} 給 {clean(s.to)}
              <span className="dim"> · 到 {formatMs(s.expires_ms)}</span>
            </span>
            <Btn className="sm" busy={act.busy} aria-label={`停止分享 ${clean(s.from)} 的 port ${s.port}`} onClick={() => stop(s)}>
              停止
            </Btn>
          </li>
        ))}
      </ul>
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
    </>
  );
}

const MODE = { ask: `收進 ${HERE} 前先問你`, auto: `直接收進 ${HERE}`, off: "不同步" };

/** 記憶同步：它的 Agent 改的怎麼進這台 */
function Memory({ h, m }: { h: HostView; m: NonNullable<HostView["memory"]> }) {
  const held = m.held ?? [];
  return (
    <>
      <span className="dim">
        Agent 的記憶：{MODE[m.mode] ?? clean(m.mode)}
        <InfoTip id={`memory-mode-${h.name}`} text={`${HERE} 改的會自動送到 ${h.name}。\n更改：uran host memory ${h.name} --mode ask、auto 或 off\nauto 時，檢討與兩台都改過的仍會問你。`} label="記憶同步的說明" />
      </span>
      {m.problem && <Dot tone="warn">記憶沒有同步：{clean(errorText(m.problem) ?? m.problem)}</Dot>}
      {held.length > 0 && (
        <span className="c-warn">
          {held.length} 個記憶檔沒有同步
          <InfoTip id={`memory-held-${h.name}`} text={`含有已登記的 Secret，或讀不到：\n${held.map(clean).join("\n")}`} label="沒有同步的檔案" />
        </span>
      )}
    </>
  );
}

export function HostsPanel({ onClose }: { onClose: () => void }) {
  const hosts = useHosts();
  return (
    <Blade title="其他主機" onClose={onClose}>
      {hosts.length > 0 && (
        <ul className="hosts-list">
          {hosts.map((h) => (
            <li key={h.name}>
              <span className="hosts-name">
                <strong>{h.name}</strong>
                <Dot tone={STATE[h.state].tone}>{STATE[h.state].text}</Dot>
              </span>
              <span className="mono dim">
                <Txt value={h.destination} />
                {h.uran && <> · uran {clean(h.uran)}</>}
              </span>
              {h.state === "version" && <span>在兩台各執行 uran update，版本相同後會自動連上</span>}
              {h.why && <Txt value={errorText(h.why) ?? h.why} />}
              {h.backup && (h.backup.problem ? <Dot tone="warn">拿不到新的備份：{clean(errorText(h.backup.problem) ?? h.backup.problem)}</Dot> : null)}
              {h.backup?.at !== undefined && (
                <span className="dim">
                  備份在 {HERE}：<When ts={new Date(h.backup.at).toISOString()} />
                  <InfoTip id={`backup-${h.name}`} text={`${h.name} 有變更時，約每 15 分鐘存一份過來。\n還原：uran backup list 找到時間，再執行 uran backup restore <時間> --host ${h.name}`} label="備份的說明" />
                </span>
              )}
              {h.memory && <Memory h={h} m={h.memory} />}
              {h.follow && <Following host={h.name} f={h.follow} />}
              {h.egress && <Outbound h={h} allowed={h.egress} />}
            </li>
          ))}
        </ul>
      )}
      <Servers />
      <p>
        {hosts.length === 0 && "還沒有加入主機。"}加入、移除與連線的設定在 <a href={href({ page: "settings", section: "hosts" })}>設定 → 主機連線</a>
      </p>
    </Blade>
  );
}
