// 設定 → 定期清理的狀態：上次何時清、釋放多少、下次何時，以及「立即清理」

import { useState } from "react";
import type { CleanupItem, CleanupView } from "../api/types";
import { POLL } from "../components/OverviewContext";
import { BadText, Confirm, Empty, InfoTip, LoadBar, MessageBar, When } from "../components/ui";
import { errorText } from "../lib/coreText";
import { shortTime } from "../lib/format";
import { useHostApi } from "../lib/hosts";
import { clean } from "../lib/text";
import { formatBytes } from "../lib/usage";
import { useAction, useApi } from "../lib/useApi";

const ITEM: Record<CleanupItem, { label: string; help: string }> = {
  package_cache: { label: "套件快取", help: "npm、NuGet、pip、uv、Cargo 下載的套件與 Cargo 的編譯中間檔。所有 Agent 共用；有 session 時等它結束才清。" },
  build_cache: { label: "建置快取", help: "建置 uran 的 image 時留下的。只清 uran 自己的，你其他專案的不動。" },
  tmp: { label: "Agent 的暫存檔", help: "Agent 容器的 /tmp 裡很久沒用的檔案。使用中的不刪；沒在執行的容器略過。" },
  trim: { label: "把空間還給 Mac", help: "在虛擬機執行 fstrim。虛擬機裡刪掉的檔案，要這樣做才會讓 Mac 的硬碟空出來。" },
};

const said = (why: string) => errorText(why) ?? clean(why);

/** 下次的時間；已經到了的寫在等什麼 */
export function nextText(v: CleanupView, now: number = Date.now()): string {
  if (v.running) return "清理中";
  if (v.next_ms === null) return "不自動清";
  return v.next_ms <= now ? "一分鐘內" : shortTime(v.next_ms, now);
}

/** 上次的結果；沒有超過設定的大小時沒有清 */
export function freedText(v: CleanupView): string {
  if (v.last_ms === null) return "—";
  return v.left === null ? formatBytes(v.freed) : `${formatBytes(v.left)}，還不用清`;
}

export function CleanupStatus() {
  const api = useHostApi();
  const { data, error, initial, refreshing, reload } = useApi<CleanupView[]>("/api/cleanup", POLL);
  const act = useAction();
  const [asking, setAsking] = useState(false);
  const rows = (data ?? []).filter((v) => v.usable);
  const running = rows.some((v) => v.running);
  const run = (item: CleanupItem) => void act.run(() => api("/api/cleanup/run", { method: "POST", body: { item } }), `已開始清理${ITEM[item].label}`).then(reload);
  return (
    <section className="fcard" aria-label="清理狀態">
      <MessageBar error={(data && error) ?? act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <LoadBar on={refreshing && !initial} />
      <div className="tw">
        <table className="grid">
          <thead>
            <tr>
              <th>項目</th>
              <th>上次</th>
              <th className="num t-opt-s">釋放</th>
              <th className="t-opt-s">下次</th>
              <th className="up-acts-h">操作</th>
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 && <Empty cols={5} loading={initial} error={data === null ? error : null} onRetry={reload} />}
            {rows.map((v) => {
              const { label, help } = ITEM[v.item];
              return (
                <tr key={v.item}>
                  <td className="t-main">
                    {label} <InfoTip id={`cleanup-${v.item}`} text={help} label={`${label}的說明`} />
                    <span className="t-more-s t-sub">
                      {v.last_ms !== null && `${freedText(v)} · `}下次：{nextText(v)}
                    </span>
                    {v.waiting !== null && <span className="t-sub">等待中：{said(v.waiting)}</span>}
                    {v.problem !== null && <BadText>沒清成：{said(v.problem)}</BadText>}
                  </td>
                  <td className="dim"><When ts={v.last_ms} /></td>
                  <td className="num t-opt-s">{freedText(v)}</td>
                  <td className="dim t-opt-s">{nextText(v)}</td>
                  <td>
                    <button type="button" className="btn sm" aria-label={`立即清理${label}`} disabled={act.busy || running} onClick={() => (v.item === "package_cache" ? setAsking(true) : run(v.item))}>
                      立即清理
                    </button>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      <Confirm
        message={asking ? "清除全部 Agent 的套件快取？" : null}
        facts={[
          ["清除", "npm、NuGet、pip、uv、Cargo 下載的套件與 Cargo 的編譯中間檔"],
          ["之後", "下次安裝重新下載，下次編譯從頭開始"],
        ]}
        title="清除套件快取"
        confirmLabel="清除"
        danger
        onCancel={() => setAsking(false)}
        onConfirm={() => {
          setAsking(false);
          run("package_cache");
        }}
      />
    </section>
  );
}
