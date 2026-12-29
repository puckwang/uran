// 頂列的主機連線狀態 (docs/hosts.md#連線狀態)：主機圖示加燈號，點開看每一台。沒有加入主機時不顯示

import type { HostView } from "../api/types";
import { lastSeenAt, useHosts } from "../lib/hosts";
import { hostRows, lampOf, lampText, setHostsPanel, summarize, type Lamp } from "../lib/hostStatus";
import { TICK_MS, useTick } from "../lib/stamp";
import { Icon } from "./Icon";
import { Menu } from "./Menu";

/** 顏色之外，旁邊一定有字 (都連上與重新連線中的在按鈕名稱裡) */
const Light = ({ lamp }: { lamp: Lamp }) => <i className={`hs-lamp ${lamp}`} aria-hidden="true" />;

function Panel({ hosts, onManage }: { hosts: readonly HostView[]; onManage: () => void }) {
  const now = useTick(1000);
  const sorted = [...hosts.filter((h) => h.state !== "connected"), ...hosts.filter((h) => h.state === "connected")];
  return (
    <div className="hs-panel">
      <ul>
        {sorted.map((h) => (
          <li key={h.name}>
            <div className="hs-h">
              <Icon name="server" size={14} />
              <strong>{h.name}</strong>
              <span className="sp" />
              <Light lamp={lampOf(h, now)} />
              <span className={`hs-w ${lampOf(h, now)}`}>{lampText(h, now)}</span>
            </div>
            <dl>
              {hostRows(h, now, lastSeenAt(h.name)).map(([k, v]) => (
                <div key={k}>
                  <dt>{k}</dt>
                  <dd>{v}</dd>
                </div>
              ))}
            </dl>
          </li>
        ))}
      </ul>
      <a className="hs-more" href="#/system" onClick={onManage}>
        管理主機
      </a>
    </div>
  );
}

export function HostStatus({ narrow }: { narrow: boolean }) {
  const hosts = useHosts();
  // 斷線一段時間後由黃燈變紅燈
  const now = useTick(hosts.some((h) => h.state !== "connected") ? 1000 : TICK_MS);
  if (hosts.length === 0) return null;
  const { lamp, text, label } = summarize(hosts, now, narrow);
  return (
    <>
      <Menu
        panel
        label={`主機連線：${label}`}
        title={label}
        buttonClass="hdr-st hdr-hosts"
        button={
          <>
            <span className="hs-box">
              <Icon name="server" size={18} />
              <Light lamp={lamp} />
            </span>
            {text !== "" && <span className="hs-n">{text}</span>}
          </>
        }
      >
        {({ close }) => (
          <Panel
            hosts={hosts}
            onManage={() => {
              setHostsPanel(true);
              close(false);
            }}
          />
        )}
      </Menu>
      <span className="hdr-vsep" aria-hidden="true" />
    </>
  );
}
