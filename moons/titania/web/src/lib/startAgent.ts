// 新增對話時先選的 Agent (`web.new_chat_agent`；docs/configuration.md)：`<agent>`，其他主機的為 `<主機>/<agent>`

import { useEffect, useState } from "react";
import type { AgentView, ConfigView } from "../api/types";
import { apiOn, hostKey, useHost, type HostName } from "./hosts";
import { chatDraft, NEW } from "./chatDrafts";
import { outgoing } from "./outbox";
import { go } from "./router";

export const START_AGENT = "web.new_chat_agent";

/** 設定的值 → 哪一台的哪個 Agent；沒有設定為 null */
export function parseStart(v: unknown): { host: HostName; agent: string } | null {
  if (typeof v !== "string" || v === "") return null;
  const at = v.indexOf("/");
  return at < 0 ? { host: null, agent: v } : { host: v.slice(0, at), agent: v.slice(at + 1) };
}

let here = false;
/** 在新增對話頁改選這台電腦：這一次不再換到設定的那一台 */
export const stayHere = (): void => void (here = true);

/** 等其他主機回應多久；超過就照沒有設定的 */
const WAIT_MS = 3000;

/**
 * 沒有指定 Agent 時先選哪個；`undefined`：還在讀。設定的在其他主機時換到那一台的新增對話；
 * 那台連不上、Agent 不存在，或這裡還有沒送出的第一句時留在這裡。
 */
export function useStartAgent(asked: string | null): string | null | undefined {
  const host = useHost();
  const [got, setGot] = useState<string | null | undefined>(undefined);
  useEffect(() => {
    const stay = here;
    here = false;
    const key = hostKey(host, NEW);
    if (asked !== null || chatDraft(key) !== "" || outgoing(key).length > 0) return setGot(null);
    setGot(undefined);
    const stop = new AbortController();
    void (async () => {
      const start = parseStart((await apiOn(null)<ConfigView>("/api/settings/config", { signal: stop.signal })).entries.find((e) => e.key === START_AGENT)?.value);
      if (start === null || (start.host !== host && (host !== null || stay))) return null;
      if (start.host === host) return start.agent;
      const list = await apiOn(start.host)<AgentView[]>("/api/agents", { signal: AbortSignal.any([stop.signal, AbortSignal.timeout(WAIT_MS)]) });
      if (!list.some((a) => a.configured && a.name === start.agent)) return null;
      if (!stop.signal.aborted) go({ page: "newChat", agent: null, host: start.host }, true);
      return undefined;
    })()
      .catch(() => null)
      .then((v) => !stop.signal.aborted && setGot(v));
    return () => stop.abort();
  }, [asked, host]);
  return asked !== null ? null : got;
}
