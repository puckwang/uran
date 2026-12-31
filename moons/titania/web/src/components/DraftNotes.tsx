// MR 任務上 bot 的 draft note (gitlab.mr.comment_draft)：純文字列出，全部送出與逐則刪除 (都先確認)

import { useHostApi } from "../lib/hosts";
import { type ReactNode, useState } from "react";

import type { DraftList, DraftView, Published } from "../api/types";
import { currentIds, MAX_DRAFTS_SHOWN, originLabel, publishMessage, publishableIds, staleDraft, staleFactLabel } from "../lib/drafts";
import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";
import { Waiting } from "./Orbit";
import { Btn, Confirm, InfoTip, InlineError, MessageBar, Tip, Txt } from "./ui";
import { Refd, RefText } from "./RefText";

const HELP =
  "Agent 在 MR 的留言先存成 draft，GitLab 上只有 bot 看得到，送出後才公開。\n只送出這裡列出的，之後新增的不會一起送。\n標示「其他任務」「已結束」「來源不明」的，可能是過時的審查意見。";

/** 送出：`all` 為清單上的全部 (含過時的可能)，否則只有本任務的 */
type Pending = { kind: "publish"; ids: number[]; stale: DraftView[]; all: boolean } | { kind: "delete"; d: DraftView };

const where = (d: DraftView) => (d.path ? `${d.path}${d.line ? `:${d.line}` : ""}` : d.reply ? "回覆討論串" : "MR 留言");

export function DraftNotes({ taskId }: { taskId: number }) {
  const api = useHostApi();
  const [open, setOpen] = useState(false);
  const { data, error, initial, refreshing, reload } = useApi<DraftList>(open ? `/api/tasks/${taskId}/drafts` : null);
  const action = useAction();
  /** 按下的動作 (轉圈只在按下的那顆) */
  const [doing, setDoing] = useState<"all" | "current" | "delete" | null>(null);
  const [confirming, setConfirming] = useState<Pending | null>(null);

  const run = async (p: Pending) => {
    setDoing(p.kind === "delete" ? "delete" : p.all ? "all" : "current");
    if (p.kind === "publish") {
      const out: { r?: Published } = {};
      await action.run(async () => {
        out.r = await api<Published>(`/api/tasks/${taskId}/drafts/publish`, { method: "POST", body: { draft_ids: p.ids } });
      });
      if (out.r) {
        const m = publishMessage(out.r);
        if (m.notice) action.setNotice(m.notice);
        if (m.error) action.setError(m.error);
      }
    } else {
      await action.run(() => api(`/api/tasks/${taskId}/drafts/delete`, { method: "POST", body: { draft_id: p.d.id } }), "已刪除 draft note");
    }
    reload();
  };

  // 過時的可能：別的任務、已結束的任務、來源不明的 draft
  const stale = data ? data.drafts.filter((d) => staleDraft(d, taskId)) : [];
  const current = data ? currentIds(data, taskId) : null;

  return (
    <section className="tk-drafts" aria-label="Bot 的 draft note">
      <h3 className="tk-h">
        Bot 的 draft note <InfoTip id={`drafts-help-${taskId}`} text={HELP} />
      </h3>
      {!open ? (
        <Btn onClick={() => setOpen(true)}>檢視 draft note</Btn>
      ) : (
        <>
          <MessageBar error={action.error} notice={action.notice} onClose={action.error ? () => action.setError(null) : undefined} />
          <InlineError error={error} onRetry={reload} />
          {initial && <Waiting text="讀取 draft note 中" small />}
          {data && data.drafts.length === 0 && <div className="empty">沒有 draft note</div>}
          {data && data.drafts.length > 0 && (
            <>
              <ol className="tk-draft-list">
                {data.drafts.map((d) => (
                  <li key={d.id}>
                    <div className="tk-draft-h">
                      <span className="dim">
                        <RefText value={where(d)} />
                      </span>
                      {originLabel(d, taskId) && (
                        <span className="tag warn tk-draft-origin">{originLabel(d, taskId)}</span>
                      )}
                      <span className="sp" />
                      <Btn className="danger sm" disabled={action.busy} onClick={() => setConfirming({ kind: "delete", d })}>
                        刪除
                      </Btn>
                    </div>
                    <pre className="pre">
                      <Refd text={clean(d.note)} />
                      {d.truncated ? "…" : ""}
                    </pre>
                  </li>
                ))}
              </ol>
              {data.total > data.drafts.length && <div className="dim">只列出前 {data.drafts.length} 則 (共 {data.total} 則)</div>}
              <div className="tk-actions">
                {stale.length > 0 && current !== null && (
                  <Btn
                    primary
                    busy={action.busy && doing === "current"}
                    disabled={action.busy}
                    onClick={() => setConfirming({ kind: "publish", ids: current, stale: [], all: false })}
                  >
                    只送出本任務的 {current.length} 則
                  </Btn>
                )}
                <Btn
                  primary={stale.length === 0}
                  busy={action.busy && doing === "all"}
                  disabled={action.busy || publishableIds(data) === null}
                  onClick={() => {
                    const ids = publishableIds(data);
                    if (ids) setConfirming({ kind: "publish", ids, stale, all: true });
                  }}
                >
                  全部送出
                </Btn>
                {publishableIds(data) === null && (
                  <Tip text={`超過 ${MAX_DRAFTS_SHOWN} 則時無法一次送出 (只能送出看過的)：先刪除不要的，或在 GitLab 上分批送出`} />
                )}
                <Btn disabled={action.busy} busy={refreshing} onClick={reload}>
                  重新整理
                </Btn>
              </div>
            </>
          )}
        </>
      )}
      <Confirm
        message={
          confirming === null
            ? null
            : confirming.kind === "publish"
              ? confirming.stale.length > 0
                ? `送出 ${confirming.ids.length} 則 draft note？其中 ${confirming.stale.length} 則不屬於這個任務或任務已結束，可能是過時的審查意見。`
                : `送出 ${confirming.ids.length} 則 draft note？`
              : "刪除這則 draft note？"
        }
        title={confirming?.kind === "publish" ? "送出 draft note" : "刪除 draft note"}
        confirmLabel={confirming?.kind === "publish" ? (confirming.all ? "全部送出" : "送出") : "刪除"}
        danger
        facts={
          confirming?.kind === "publish"
            ? [
                ["數量", `${confirming.ids.length} 則 (上面列出的；之後才新增的不會送出)`],
                ...confirming.stale.map((d): [string, ReactNode] => [
                  staleFactLabel(d, taskId),
                  <Txt value={`${where(d)}：${clean(d.note).slice(0, 120)}`} />,
                ]),
                ["公開", "送出後成為 MR 上的一般留言，所有看得到 MR 的人都看得到，無法改回 draft"],
              ]
            : confirming?.kind === "delete"
              ? [
                  ["位置", <RefText value={where(confirming.d)} />],
                  ["內容", <Txt value={clean(confirming.d.note).slice(0, 200)} />],
                  ["結果", "從 GitLab 刪除，無法復原"],
                ]
              : undefined
        }
        onCancel={() => setConfirming(null)}
        onConfirm={() => {
          const c = confirming;
          setConfirming(null);
          if (c) void run(c);
        }}
      />
    </section>
  );
}
