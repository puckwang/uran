// 待辦中的提醒 (lib/alerts)：頂列的數字與待辦頁共用。

import { apiOn, HostTag, type HostName, useRemotes } from "../lib/hosts";
import { useState } from "react";

import type { DashboardView, MigrationView, PendingItem, QuotaView, SystemView, TermsView } from "../api/types";
import { allAlerts, canSkip, isDismissed, setDismissed, useDismissed, type Alert, onHostAlerts } from "../lib/alerts";
import { formatMs, shortTime } from "../lib/format";
import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";
import { POLL } from "./OverviewContext";
import { Confirm, InlineError, MessageBar, Txt, PlainBtn } from "./ui";
import { RefText } from "./RefText";

function Row({ a, now, busy, onSkip, onAck, onApply }: { a: Alert; now: number; busy: boolean; onSkip: () => void; onAck: () => void; onApply: (() => void) | null }) {
  return (
    <li>
      <span className={`sev ${a.tone}`} role="img" aria-label={a.tone === "bad" ? "嚴重" : "注意"}>
        !
      </span>
      <span className="al-t">
        <RefText value={a.text} of={a} /> <HostTag host={a.host} />
        {a.at && (
          <span className="dim num al-time" title={formatMs(a.at.getTime())}>
            {shortTime(a.at.getTime(), now)}
          </span>
        )}
      </span>
      <span className="al-acts">
        {a.link && (
          <a className="apb" href={a.link.href} target="_blank" rel="noopener noreferrer">
            {a.link.label}
          </a>
        )}
        {a.go && (
          <a className="apb" href={a.go.to}>
            {a.go.label}
          </a>
        )}
        {a.migrate && (
          <PlainBtn className="apb" busy={busy} disabled={onApply === null} onClick={onApply ?? undefined}>
            套用
          </PlainBtn>
        )}
        {a.ack && (
          <PlainBtn className="apb no" busy={busy} onClick={onAck}>
            解除
          </PlainBtn>
        )}
        {/* 誘餌檔 (紅)、設定遷移不能略過 */}
        {canSkip(a) && (
          <button type="button" className="ax" aria-label={`略過：${clean(a.text)}`} title="略過 24 小時" onClick={onSkip}>
            ×
          </button>
        )}
      </span>
    </li>
  );
}

/** `detail`：待辦頁 (另讀誘餌檔與設定遷移的細節) */
export function useAlerts(detail: boolean) {
  const pending = useApi<PendingItem[]>("/api/pending", POLL);
  const sys = useApi<SystemView>("/api/system", POLL);
  const quota = useApi<QuotaView>("/api/quota", POLL);
  const terms = useApi<TermsView>("/api/terms", POLL);
  // 誘餌檔的細節 (哪個環境、解除)：只在待辦頁讀
  const dash = useApi<DashboardView>(detail ? "/api/dashboard?range=1h" : null, POLL);
  // 其他主機的
  const [pendings, systems, quotas, termsBy, dashes] = [useRemotes<PendingItem[]>("/api/pending"), useRemotes<SystemView>("/api/system"), useRemotes<QuotaView>("/api/quota"), useRemotes<TermsView>("/api/terms"), useRemotes<DashboardView>(detail ? "/api/dashboard?range=1h" : null)];
  const [dismissed, saveDismissed] = useDismissed();
  const now = Date.now();
  const alertsOf = (p: PendingItem[] | null, s: SystemView | null, q: QuotaView | null, t: TermsView | null, d: DashboardView | null) =>
    allAlerts({ pending: p, outdated: s?.outdated?.length ?? 0, quota: q, terms: t, ...(d ? { decoys: d.decoys, agents: d.agent_meta } : {}) }, now);
  const all = [
    ...alertsOf(pending.data, sys.data, quota.data, terms.data, dash.data),
    ...pendings.flatMap(({ host, data }) => {
      const of = <T,>(rows: readonly { host: HostName; data: T | null }[]): T | null => rows.find((r) => r.host === host)?.data ?? null;
      return host === null ? [] : onHostAlerts(host, alertsOf(data, of(systems), of(quotas), of(termsBy), of(dashes)));
    }),
    // 嚴重的在前 (各台內的順序不變)
  ].sort((a, b) => Number(b.tone === "bad") - Number(a.tone === "bad"));
  // 紅色 (誘餌檔、條款風險) 不能略過：存的略過紀錄也不採用
  const skippable = (a: Alert) => canSkip(a) && isDismissed(dismissed, a.key, now);
  const items = all.filter((a) => !skippable(a));
  // 等待追認的設定遷移：有這一項且在待辦頁時才讀內容 (名稱與放寬的項目)
  const migrations = useApi<MigrationView[]>(detail && all.some((a) => a.migrate) ? "/api/settings/migrations" : null, POLL);
  const migration = migrations.data?.[0] ?? null;
  const shown = items.map((a) => (a.migrate && migration ? { ...a, text: `設定遷移等你套用：${migration.name}` } : a));
  const skipped = all.filter(skippable);
  const errors = [pending.error && "待辦", sys.error && "系統", quota.error && "配額", terms.error && "條款風險"].filter(Boolean) as string[];
  const reload = () => {
    pending.reload();
    dash.reload();
    migrations.reload();
  };
  return { items: shown, skipped, errors, migration, reload, skip: (a: Alert) => saveDismissed(setDismissed(dismissed, a.key, now)), restore: (a: Alert) => saveDismissed(setDismissed(dismissed, a.key, null)) };
}
export type Alerts = ReturnType<typeof useAlerts>;

/** 一級的提醒；`skipped`：連同已略過的 (在通知的最後) */
export function AlertList({ of, items, skipped = [] }: { of: Alerts; items: readonly Alert[]; skipped?: readonly Alert[] }) {
  const [acking, setAcking] = useState<{ env: string; host: HostName } | null>(null);
  const [applying, setApplying] = useState<MigrationView | null>(null);
  const action = useAction();
  const now = Date.now();
  const { migration } = of;
  return (
    <>
      <InlineError error={action.error} />
      {items.length > 0 && (
        <ul className="al-list">
          {items.map((a) => (
            <Row key={a.key} a={a} now={now} busy={action.busy} onSkip={() => of.skip(a)} onAck={() => setAcking({ env: a.ack!, host: a.host ?? null })} onApply={migration ? () => setApplying(migration) : null} />
          ))}
        </ul>
      )}
      {skipped.length > 0 && (
        <details className="al-skipped">
          <summary>已略過 {skipped.length} 項 (24 小時後再出現)</summary>
          <ul className="al-list">
            {skipped.map((a) => (
              <li key={a.key} className="skipped">
                <span className="sev off" role="img" aria-label="已略過">
                  !
                </span>
                <span className="al-t dim">
                  <RefText value={a.text} of={a} /> <HostTag host={a.host} />
                </span>
                <span className="al-acts">
                  <button type="button" className="apb" onClick={() => of.restore(a)}>
                    還原
                  </button>
                </span>
              </li>
            ))}
          </ul>
        </details>
      )}
      <MessageBar error={null} notice={action.notice} />
      <Confirm
        message={applying ? `套用設定遷移 ${applying.name}？` : null}
        facts={applying ? [["放寬", <Txt key="r" className="mig-r" value={applying.reason} />], ["生效", "下次 uran start"]] : []}
        title="套用設定遷移"
        confirmLabel="套用"
        danger
        onCancel={() => setApplying(null)}
        onConfirm={() => {
          const target = applying!;
          setApplying(null);
          void action.run(() => apiOn(null)("/api/settings/migrations/apply", { method: "POST", body: { name: target.name } }), "已寫入設定；套用後才會生效").then(() => {
            of.reload();
          });
        }}
      />
      <Confirm
        message={acking === null ? null : `解除 ${acking.host === null ? "" : `${acking.host} 上 `}${acking.env} 的鎖？下一個 session 會再啟動這個環境。請先在稽核紀錄確認是誰碰了誘餌檔。`}
        title="解除誘餌檔的鎖"
        confirmLabel="解除"
        danger
        onCancel={() => setAcking(null)}
        onConfirm={() => {
          const { env, host } = acking!;
          setAcking(null);
          void action.run(() => apiOn(host)("/api/decoy/ack", { method: "POST", body: { name: env } })).then(() => {
            of.reload();
          });
        }}
      />
    </>
  );
}
