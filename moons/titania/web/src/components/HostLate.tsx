// 合計與紀錄少了連不上的主機時，寫在內容旁 (docs/hosts.md)

import { formatHm } from "../lib/format";
import { lastSeenAt, useHosts, useMerging } from "../lib/hosts";

/** `sum`：合計；`log`：紀錄。`seen`：那一台的資料讀到幾點 (null：沒有) */
export function HostLate({ what, seen = lastSeenAt }: { what: "sum" | "log"; seen?: (host: string) => number | null }) {
  const hosts = useHosts();
  if (!useMerging()) return null;
  return hosts
    .filter((h) => h.state !== "connected")
    .map((h) => {
      const at = seen(h.name);
      const hm = at === null ? "" : formatHm(new Date(at));
      const text = what === "sum" ? (at === null ? `不含 ${h.name}，還沒收到它的資料` : `${h.name} 只算到 ${hm}`) : at === null ? `不含 ${h.name}，連上後才看得到` : `${h.name} ${hm} 之後的紀錄，連上後才看得到`;
      return (
        <p key={h.name} className="host-late">
          {text}
        </p>
      );
    });
}
