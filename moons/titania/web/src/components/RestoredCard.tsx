// 待辦的「還原後暫停」：一台一張，每件事選繼續或不做 (docs/backup.md)

import { useState } from "react";
import type { RestoredView } from "../api/types";
import { ApiError } from "../api/client";
import { errorText } from "../lib/coreText";
import { apiOn, HostTag, useHost, useHref, type OnHost } from "../lib/hosts";
import { restoredKind } from "../lib/restored";
import { clean } from "../lib/text";
import { useAction } from "../lib/useApi";
import { Btn, Confirm, InfoTip, MessageBar, Txt } from "./ui";
import { RefText } from "./RefText";

const FIRST = 5;

export function RestoredCard({ host, items, reload }: { host: string | null; items: OnHost<RestoredView>[]; reload: () => void }) {
  const href = useHref();
  const pageHost = useHost();
  const act = useAction();
  const [all, setAll] = useState(false);
  const [asking, setAsking] = useState<boolean | null>(null);
  const decide = async (list: readonly OnHost<RestoredView>[], resume: boolean) => {
    const failed: string[] = [];
    await act.run(async () => {
      for (const r of list) {
        try {
          await apiOn(host ?? pageHost)("/api/restored/decide", { method: "POST", body: { id: r.id, resume } });
        } catch (e) {
          const why = e instanceof ApiError ? (errorText(e.message) ?? e.message) : "請求失敗";
          failed.push(`${restoredKind(r.kind)}：${clean(why)}`);
        }
      }
    });
    if (failed.length > 0) act.setError(`${failed.length} 件沒有完成：${failed.slice(0, 3).join("；")}`);
    reload();
  };
  const shown = all ? items : items.slice(0, FIRST);
  return (
    <section className="rv-card rs-card" aria-label="還原後暫停">
      <div className="rv-card-h">
        <strong>還原後暫停 {items.length} 件</strong>
        <InfoTip id={`restored-${host ?? ""}`} text={"備份之後可能已經做過。選「繼續」會再做一次。"} />
        <HostTag host={host ?? undefined} />
        <span className="sp" />
        {items.length > 1 && (
          <>
            <Btn className="sm" disabled={act.busy} onClick={() => setAsking(false)}>
              全部不做
            </Btn>
            <Btn className="sm" disabled={act.busy} onClick={() => setAsking(true)}>
              全部繼續
            </Btn>
          </>
        )}
      </div>
      <ul>
        {shown.map((r) => {
          const name = `${restoredKind(r.kind)}：${clean(r.text)}`;
          return (
            <li key={r.id}>
              <span className="rs-what">
                <span className="dim">
                  {restoredKind(r.kind)}
                  {r.agent !== null && (
                    <>
                      {" · "}
                      <Txt value={r.agent} />
                    </>
                  )}
                  {r.chat !== null && r.title !== null && (
                    <>
                      {" · "}
                      <a href={href({ page: "chats", id: r.chat, host })}>{clean(r.title)}</a>
                    </>
                  )}
                </span>
                <RefText className="rs-text" value={r.text} of={{ host: host ?? undefined }} />
              </span>
              <Btn className="sm" disabled={act.busy} aria-label={`不做 ${name}`} onClick={() => void decide([r], false)}>
                不做
              </Btn>
              <Btn className="sm" disabled={act.busy} aria-label={`繼續 ${name}`} onClick={() => void decide([r], true)}>
                繼續
              </Btn>
            </li>
          );
        })}
      </ul>
      {items.length > FIRST && (
        <button type="button" className="linkbtn" onClick={() => setAll((v) => !v)}>
          {all ? "收合" : `全部 ${items.length} 件`}
        </button>
      )}
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <Confirm
        message={asking === null ? null : asking ? `這 ${items.length} 件會再做一次，已經做過的會重複。` : `這 ${items.length} 件都不會做，之後不能再選。`}
        title={asking ? "全部繼續" : "全部不做"}
        confirmLabel={asking ? "全部繼續" : "全部不做"}
        onCancel={() => setAsking(null)}
        onConfirm={() => {
          const resume = asking;
          setAsking(null);
          if (resume !== null) void decide(items, resume);
        }}
      />
    </section>
  );
}
