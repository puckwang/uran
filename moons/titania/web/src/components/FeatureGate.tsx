// 可開關的功能：全站共用的狀態，與關著的頁面 (docs/configuration.md「功能」)。

import { useEffect, useMemo, type ReactNode } from "react";
import { api } from "../api/client";
import type { ConfigView, FlowList } from "../api/types";
import { Features, featureState, PAGE_FEATURE, useFeatures } from "../lib/features";
import { href, type Page } from "../lib/router";
import { clean } from "../lib/text";
import { useAction, useApi, useReloadOn } from "../lib/useApi";
import { POLL } from "./OverviewContext";
import { Btn, MessageBar, PageTitle, Txt } from "./ui";

/** `at`：目前的頁面 (換頁時重讀) */
export function FeaturesProvider({ at, children }: { at: string; children: ReactNode }) {
  const { data, error, reload } = useApi<ConfigView>("/api/settings/config");
  // 在別處改過 (CLI、別的分頁、核准 Agent 的提議)：換頁或回到這個視窗時重讀
  useReloadOn(at, reload);
  useEffect(() => {
    const onShow = () => {
      if (document.visibilityState === "visible") reload();
    };
    document.addEventListener("visibilitychange", onShow);
    window.addEventListener("focus", onShow);
    return () => {
      document.removeEventListener("visibilitychange", onShow);
      window.removeEventListener("focus", onShow);
    };
  }, [reload]);
  const state = useMemo(() => featureState(data?.entries ?? null, error, reload), [data, error, reload]);
  return <Features.Provider value={state}>{children}</Features.Provider>;
}

/** 功能關著時 (直接開網址、舊書籤)：說明與開啟的連結，取代頁面 */
export function FeatureGate({ page, title, children }: { page: Page; title: string; children: ReactNode }) {
  const features = useFeatures();
  const f = PAGE_FEATURE[page];
  if (f === undefined || features.on(f)) return children;
  if (!features.ready) return <div className="page" aria-busy="true" />;
  return (
    <div className="page">
      <PageTitle title={title} />
      <div className="empty">
        {title}沒有開啟
        <span className="empty-act">
          <a className="btn" href={href({ page: "settings", section: "features" })}>
            到「設定 → 功能」開啟
          </a>
        </span>
      </div>
      {f === "flows" && <OpenRuns />}
    </div>
  );
}

/** 流程關著：還沒結束的執行停在目前的步驟，只能停止 */
function OpenRuns() {
  const { data, reload } = useApi<FlowList>("/api/flows", POLL);
  const act = useAction();
  const runs = (data?.runs ?? []).filter((r) => r.status !== "done" && r.status !== "stopped");
  if (runs.length === 0) return <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />;
  return (
    <section className="fcard" aria-label="還沒結束的執行">
      <h3>還沒結束的執行</h3>
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      {runs.map((r) => (
        <div key={r.id} className="frow">
          <span className="frow-k">
            <Txt value={r.name} />
          </span>
          <div className="frow-c">
            <Txt className="frow-t" value={r.text} />
            <Btn className="sm" disabled={act.busy} aria-label={`停止 ${clean(r.name)}`} onClick={() => void act.run(() => api("/api/flows/act", { method: "POST", body: { id: r.id, do: { action: "stop" } } }), "已停止").then(reload)}>
              停止
            </Btn>
          </div>
        </div>
      ))}
    </section>
  );
}
