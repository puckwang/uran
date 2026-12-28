// 系統頁的「其他主機」：加入的主機與連線狀態、加入的指令 (docs/hosts.md)。加入與移除只在主機的終端機做

import type { FollowExtra, FollowView, HostView } from "../api/types";
import { errorText } from "../lib/coreText";
import { apiOn, useHosts } from "../lib/hosts";
import { clean } from "../lib/text";
import { useAction } from "../lib/useApi";
import { Blade, Btn, CopyButton, Dot, InfoTip, MessageBar, Txt, type Tone } from "./ui";

const STATE: Record<HostView["state"], { tone: Tone; text: string }> = {
  connected: { tone: "ok", text: "已連線" },
  connecting: { tone: "run", text: "連線中" },
  version: { tone: "warn", text: "版本不同" },
  failed: { tone: "bad", text: "連不上" },
};

function Line({ text, label }: { text: string; label: string }) {
  return (
    <div className="hosts-cmd">
      <code>{text}</code>
      <CopyButton text={text} label={label} />
    </div>
  );
}

const KIND: Record<FollowExtra["kind"], string> = { domain: "網域", npm: "npm", nuget: "NuGet", pypi: "PyPI", forward: "永久轉送", component: "環境元件" };

/** 缺的 Secret 在那一台填的方法 */
function fillWith(m: NonNullable<FollowView["missing"]>[number]): { what: string; how: string } {
  switch (m.kind) {
    case "env_secret":
      return { what: `${m.environment} 的 Secret ${m.name}`, how: `uran env secret set ${m.environment} ${m.name}` };
    case "env_secret_file":
      return { what: `${m.environment} 的檔案 ${m.name}`, how: `uran env secret-file set ${m.environment} ${m.name} <來源檔>` };
    case "registry":
      return { what: `registry 的憑證 ${m.name}`, how: `uran secret set ${m.name}` };
    case "ssh":
      return { what: `SSH key ${m.name}`, how: `uran ssh add ${m.name} --to <帳號@主機> --key <私鑰檔> --known-hosts <known_hosts 檔>` };
  }
}

/** 設定跟著這台電腦的主機：進度、還缺的 Secret、另外允許的 */
function Following({ host, f }: { host: string; f: FollowView }) {
  const act = useAction();
  const text = (s: string) => clean(errorText(s) ?? s);
  const now = f.problem ? { tone: "bad" as const, text: "設定沒有套用" } : !f.done ? { tone: "run" as const, text: "正在套用設定" } : f.restart ? { tone: "run" as const, text: "設定等重啟後生效" } : { tone: "ok" as const, text: "設定跟著這台電腦" };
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
            <InfoTip id={`missing-${host}`} text={`Secret 與金鑰不會跟著複製。在 ${host} 的終端機執行下面的指令。`} label="補上的方法" />
          </span>
          <ul>
            {f.missing!.map((m) => {
              const { what, how } = fillWith(m);
              return (
                <li key={what}>
                  {clean(what)}
                  <Line text={clean(how)} label={`補上 ${clean(m.name)} 的指令`} />
                </li>
              );
            })}
          </ul>
        </>
      )}
      {(f.extras ?? []).length > 0 && (
        <>
          <span>
            只在 {host} 允許的
            <InfoTip id={`extras-${host}`} text="核准它的 Agent 時加入的。要每台都有，請加到這台電腦的設定。" label="另外允許的說明" />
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
              {h.follow && <Following host={h.name} f={h.follow} />}
            </li>
          ))}
        </ul>
      )}
      <h3 className="hosts-h">
        加入主機
        <InfoTip id="hosts-add" text={"那台要裝相同版本的 uran，並開啟 SSH。\n檔案、容器與 Secret 都留在那台。\n它的設定會跟著這台電腦，原本的會被換掉；Secret、SSH key 與登入要在那台自己設。\n不想跟著時，拿掉指令中的 --follow。"} label="加入主機的說明" />
      </h3>
      <p>在這台電腦的終端機執行，再照印出的步驟做：</p>
      <Line text="uran host add vm 帳號@主機" label="加入的指令" />
      {hosts.length > 0 && (
        <>
          <h3 className="hosts-h">移除主機</h3>
          <Line text={`uran host remove ${hosts.length === 1 ? hosts[0]!.name : "<名稱>"}`} label="移除的指令" />
        </>
      )}
    </Blade>
  );
}
