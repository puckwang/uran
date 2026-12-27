// 頂列的鈴鐺：待處理的數量 (紅為有嚴重的)，點開為清單。
// 浮層：Esc 關閉並回到鈴鐺、點外面關閉；打開時才讀總覽資料 (誘餌檔停止的環境與解除)。

import { apiOn, HostTag, type HostName, useRemotes } from "../lib/hosts";
import { useEffect, useRef, useState } from "react";

import type { DashboardView, MigrationView, PendingItem, QuotaView, SystemView, TermsView } from "../api/types";
import { allAlerts, canSkip, isDismissed, setDismissed, useDismissed, type Alert, onHostAlerts } from "../lib/alerts";
import { formatMs, shortTime } from "../lib/format";
import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";
import { Icon } from "./Icon";
import { POLL } from "./OverviewContext";
import { Confirm, InlineError, MessageBar, Txt, PlainBtn } from "./ui";

function Row({ a, now, busy, onSkip, onAck, onApply }: { a: Alert; now: number; busy: boolean; onSkip: () => void; onAck: () => void; onApply: (() => void) | null }) {
  return (
    <li>
      <span className={`sev ${a.tone}`} role="img" aria-label={a.tone === "bad" ? "嚴重" : "注意"}>
        !
      </span>
      <span className="bell-t">
        <Txt value={a.text} /> <HostTag host={a.host} />
        {a.at && (
          <span className="dim num bell-time" title={formatMs(a.at.getTime())}>
            {shortTime(a.at.getTime(), now)}
          </span>
        )}
      </span>
      <span className="bell-acts">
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

export function Bell() {
  const [open, setOpen] = useState(false);
  const [acking, setAcking] = useState<{ env: string; host: HostName } | null>(null);
  const wrap = useRef<HTMLDivElement>(null);
  const btn = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const pending = useApi<PendingItem[]>("/api/pending", POLL);
  const sys = useApi<SystemView>("/api/system", POLL);
  const quota = useApi<QuotaView>("/api/quota", POLL);
  const terms = useApi<TermsView>("/api/terms", POLL);
  // 誘餌檔的細節 (哪個環境、解除)：只在打開時讀
  const dash = useApi<DashboardView>(open ? "/api/dashboard?range=1h" : null, POLL);
  // 其他主機的
  const [pendings, systems, quotas, termsBy, dashes] = [useRemotes<PendingItem[]>("/api/pending"), useRemotes<SystemView>("/api/system"), useRemotes<QuotaView>("/api/quota"), useRemotes<TermsView>("/api/terms"), useRemotes<DashboardView>(open ? "/api/dashboard?range=1h" : null)];
  const action = useAction();
  const [applying, setApplying] = useState<MigrationView | null>(null);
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
  // 等待確認的設定遷移：有這一項且打開時才讀內容 (名稱與放寬的項目)
  const migrations = useApi<MigrationView[]>(open && all.some((a) => a.migrate) ? "/api/settings/migrations" : null, POLL);
  const migration = migrations.data?.[0] ?? null;
  const shown = items.map((a) => (a.migrate && migration ? { ...a, text: `設定遷移等你套用：${migration.name}` } : a));
  const skipped = all.filter(skippable);
  const bad = items.some((a) => a.tone === "bad");
  const errors = [pending.error && "待處理", sys.error && "系統", quota.error && "配額", terms.error && "條款風險"].filter(Boolean) as string[];

  const close = (focus: boolean) => {
    setOpen(false);
    if (focus) btn.current?.focus();
  };
  // 點外面關閉 (確認對話框開著時不關)
  useEffect(() => {
    if (!open) return;
    const onDown = (e: PointerEvent) => {
      if (acking === null && applying === null && wrap.current && e.target instanceof Node && !wrap.current.contains(e.target)) setOpen(false);
    };
    document.addEventListener("pointerdown", onDown);
    return () => document.removeEventListener("pointerdown", onDown);
  }, [open, acking, applying]);
  // 換頁 (例如點「查看」) 時關閉
  useEffect(() => {
    if (!open) return;
    const onHash = () => setOpen(false);
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, [open]);
  // 打開時焦點移到清單 (可用 Tab 走過各個按鈕)
  useEffect(() => {
    if (open) panel.current?.focus({ preventScroll: true });
  }, [open]);

  const label = items.length > 0 ? `待處理 ${items.length} 項` : "待處理";
  return (
    <div
      className="menu-wrap"
      ref={wrap}
      onKeyDown={(e) => {
        if (e.key === "Escape" && open && acking === null && applying === null) {
          e.preventDefault();
          close(true);
        }
      }}
    >
      <button ref={btn} type="button" className="hdr-btn bell" aria-label={label} title={label} aria-expanded={open} aria-controls="bell-panel" onClick={() => setOpen((o) => !o)}>
        <Icon name="bell" size={18} />
        {items.length > 0 && (
          <span className={bad ? "bell-cnt bad" : "bell-cnt"} aria-hidden="true">
            {items.length > 99 ? "99+" : items.length}
          </span>
        )}
      </button>
      {/* 數量改變時讀出 (按鈕的名稱改變不會被讀出) */}
      <span className="sr-only" aria-live="polite">
        {items.length > 0 ? label : ""}
      </span>
      {open && (
        <div ref={panel} id="bell-panel" className="menu bell-panel" role="region" aria-label="待處理" tabIndex={-1}>
          <h2 className="bell-h">待處理</h2>
          <InlineError error={action.error} />
          {errors.length > 0 && items.length === 0 && <p className="bell-empty">讀不到：{errors.join("、")}</p>}
          {errors.length === 0 && items.length === 0 && <p className="bell-empty dim">沒有待處理的事</p>}
          {items.length > 0 && (
            <ul className="bell-list">
              {shown.map((a) => (
                <Row
                  key={a.key}
                  a={a}
                  now={now}
                  busy={action.busy}
                  onSkip={() => saveDismissed(setDismissed(dismissed, a.key, now))}
                  onAck={() => setAcking({ env: a.ack!, host: a.host ?? null })}
                  onApply={migration ? () => setApplying(migration) : null}
                />
              ))}
            </ul>
          )}
          {skipped.length > 0 && (
            <details className="bell-skipped">
              <summary>已略過 {skipped.length} 項 (24 小時後再出現)</summary>
              <ul className="bell-list">
                {skipped.map((a) => (
                  <li key={a.key} className="skipped">
                    <span className="sev off" role="img" aria-label="已略過">
                      !
                    </span>
                    <span className="bell-t dim">
                      <Txt value={a.text} /> <HostTag host={a.host} />
                    </span>
                    <span className="bell-acts">
                      <button type="button" className="apb" onClick={() => saveDismissed(setDismissed(dismissed, a.key, null))}>
                        還原
                      </button>
                    </span>
                  </li>
                ))}
              </ul>
            </details>
          )}
        </div>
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
            migrations.reload();
            pending.reload();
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
            dash.reload();
            pending.reload();
          });
        }}
      />
    </div>
  );
}
