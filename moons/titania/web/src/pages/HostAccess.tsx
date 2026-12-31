// 設定的「主機連線」：這台連到的主機與連進來的電腦 (docs/hosts.md)。只看得到，怎麼改由 TerminalOnly 說明

import { useId, type ReactNode } from "react";
import type { AccessView } from "../api/types";
import { Icon } from "../components/Icon";
import { TerminalOnly } from "../components/TerminalOnly";
import { FormSkeleton, InfoTip, LoadFailed, MessageBar, Txt } from "../components/ui";
import { HERE, HostScope, useHereName, useHost, useHosts } from "../lib/hosts";
import { allow, allowStop, followKey, hostAdd, hostDirect, hostEgress, hostFollow, hostName, hostRemove } from "../lib/terminal";
import { useApi } from "../lib/useApi";

function Row({ label, help, children }: { label: string; help?: string; children: ReactNode }) {
  const id = useId();
  return (
    <div className="frow">
      <span className="frow-k">
        <span>{label}</span>
        {help && <InfoTip id={id} text={help} />}
      </span>
      <div className="frow-c">{children}</div>
    </div>
  );
}

const Mono = ({ value }: { value: string | null }) => <span className="frow-t mono term-v">{value === null ? "—" : <Txt value={value} />}</span>;

/** 這台連到的一台主機 */
function To({ h }: { h: AccessView["hosts"][number] }) {
  const here = useHost() === null;
  const me = useHereName();
  const live = useHosts().find((x) => x.name === h.name);
  const follow = live?.follow !== undefined;
  return (
    <section className="fcard" aria-label={h.name}>
      <h3 className="host-h">
        <Icon name="server" size={14} /> {h.name}
      </h3>
      <Row label="位址">
        <Mono value={h.destination} />
      </Row>
      <Row label="主機指紋" help={`連線時指紋不同就不連。\n${h.name} 重裝而換了指紋時，要移除後重新加入。`}>
        <Mono value={h.fingerprint} />
      </Row>
      {here && (
        <Row label={`${h.name} 的設定`}>
          {live?.state === "connected" ? (
            <>
              <span className="frow-t">{follow ? `跟著 ${HERE}` : "沒有跟著別台"}</span>
              {h.public_key !== null && <TerminalOnly on={h.name} guide={hostFollow(h.public_key, h.name, !follow, HERE)} />}
            </>
          ) : (
            <span className="frow-t">連上後才知道</span>
          )}
        </Row>
      )}
      {here && (follow || h.egress) && (
        <Row label="對外網路" help={`經 ${HERE}：用 ${HERE} 的 IP 與公司 VPN，${h.name} 不能直接上網也能用。預設由 ${h.name} 自己連。`}>
          <span className="frow-t">{h.egress ? `經 ${HERE}` : `${h.name} 自己連`}</span>
          <TerminalOnly guide={hostEgress(h.name, h.egress, HERE)} />
        </Row>
      )}
      <Row label={`可以指揮 ${me} 的 Agent`} help={`${h.name} 的主對話與流程，可以指揮 ${me} 的哪些 Agent。預設沒有。\n核准仍由你決定。`}>
        <span className="frow-t">{h.directs.length === 0 ? "沒有" : h.directs.includes("*") ? "全部" : h.directs.join("、")}</span>
        <TerminalOnly guide={hostDirect(h)} />
      </Row>
      <Row label="移除">
        <TerminalOnly label="怎麼移除" guide={hostRemove(h)} />
      </Row>
    </section>
  );
}

/** 可以連進這台的電腦；`myKey`：在這台電腦看另一台時，這台電腦連過去用的公鑰 */
function From({ v, myKey }: { v: AccessView; myKey: string | null }) {
  const host = useHost();
  const me = useHereName();
  // 那台跟著的就是這台電腦
  const mine = useHosts().some((h) => h.name === host && h.follow);
  const leader = v.computers.find((c) => c.fingerprint === v.follows)?.name;
  return (
    <section className="fcard" aria-label="連進來的電腦">
      <h3>連進 {me} 的電腦</h3>
      <Row label="允許連線" help={`讓其他電腦的 uran 操作 ${me}：對話、任務與核准。預設關閉。`}>
        <span className="frow-t">{v.incoming ? "開啟" : "關閉"}</span>
        <TerminalOnly guide={(v.incoming ? allowStop : allow)(me)} />
      </Row>
      {v.incoming && (
        <Row label="電腦" help={`只列取了名稱的。\n允許的全部電腦在 ${me} 的 ~/.ssh/authorized_keys，註解是 uran-host 的那幾行。`}>
          <div className="term-list">
            {v.computers.length === 0 && <span className="frow-t">沒有取名的電腦</span>}
            {v.computers.map((c) => (
              <span key={c.fingerprint}>
                {c.name} <span className="mono dim term-v">{c.fingerprint}</span>
              </span>
            ))}
          </div>
          <TerminalOnly label="怎麼取名" guide={hostName(myKey, me)} />
        </Row>
      )}
      {v.follows !== null && (
        <Row label="設定跟著">
          <span className={leader === undefined ? "frow-t mono term-v" : "frow-t"}>{leader ?? v.follows}</span>
          {mine && myKey !== null ? <TerminalOnly guide={hostFollow(myKey, host!, false, HERE)} /> : <TerminalOnly guide={followKey(me)} on={{ named: leader ?? "被跟著的電腦" }} />}
        </Row>
      )}
    </section>
  );
}

/** 在這台電腦看另一台：讀這台電腦連過去用的公鑰 */
function FromHere({ v }: { v: AccessView }) {
  const host = useHost();
  return (
    <HostScope host={null}>
      <WithKey name={host!} v={v} />
    </HostScope>
  );
}

function WithKey({ name, v }: { name: string; v: AccessView }) {
  const here = useApi<AccessView>("/api/settings/access").data;
  return (
    <HostScope host={name}>
      <From v={v} myKey={here?.hosts.find((h) => h.name === name)?.public_key ?? null} />
    </HostScope>
  );
}

export function HostAccess() {
  const host = useHost();
  const me = useHereName();
  const { data, error, initial, reload } = useApi<AccessView>("/api/settings/access");
  if (data === null) return initial ? <FormSkeleton rows={4} /> : <LoadFailed error={error ?? ""} onRetry={reload} />;
  return (
    <>
      <MessageBar error={error} />
      <div className="form">
        {data.hosts.map((h) => (
          <To key={h.name} h={h} />
        ))}
        {host === null && (
          <section className="fcard" aria-label="加入主機">
            <h3>加入主機</h3>
            <Row label="其他電腦的 uran">
              <TerminalOnly label="怎麼加入" guide={hostAdd(me)} />
            </Row>
          </section>
        )}
        {host === null ? <From v={data} myKey={null} /> : <FromHere v={data} />}
      </div>
    </>
  );
}
