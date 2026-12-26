// 這個分頁的前端是舊版 (lib/build)：提示重新整理。留言與對話的草稿帶到新的頁面，其他未儲存的修改先確認放棄。

import { useEffect, useRef, useState } from "react";
import { activeWrites, canStream, reachable } from "../api/client";
import { artifactDraftCount } from "../lib/artifactDraft";
import { checkDue, useStale } from "../lib/build";
import { dropStash, stashDrafts, stashOnReload } from "../lib/chatDrafts";
import { hasOutgoing } from "../lib/outbox";
import { allowReload, unsavedCount, volatileCount } from "../lib/unsaved";
import { Icon } from "./Icon";
import { Btn, Confirm } from "./ui";

/** 重新整理前要確認的事；沒有時為 null。`writes`：還沒收到結果的寫入 (可能沒送到，也可能已完成) */
export function lossText(unsaved: number, kept: boolean, writes: number): string | null {
  if (writes > 0) return `還有 ${writes} 個操作在進行，現在重新整理可能中斷，正在送出的內容${unsaved > 0 || !kept ? "與未儲存的變更" : ""}不會保留。仍要重新整理？`;
  const lost = [unsaved > 0 ? `${unsaved} 項未儲存的變更` : "", kept ? "" : "留言與對話的草稿"].filter(Boolean).join("與");
  return lost === "" ? null : `放棄${unsaved > 0 ? " " : ""}${lost}？`;
}

/** 重新整理會失去的項數。開著的對話框一定算 (填到一半的欄位、還沒回答的警告)，重新登入的除外 */
function atRisk(): number {
  const dialog = document.querySelector("dialog[open]:not(.relogin)") !== null;
  return Math.max(unsavedCount() + volatileCount() + artifactDraftCount(), dialog ? 1 : 0);
}

function reload(): void {
  stashOnReload();
  // 沒有未儲存的修改時沒有 beforeunload 的詢問，不留下標記
  if (unsavedCount() > 0 || hasOutgoing()) allowReload();
  window.location.reload();
}

/** 登入畫面多久問一次 (沒有串流，也就沒有其他請求會帶回 build id) */
const CHECK_MS = 60_000;

/** 還不知道是舊版時：回到這個視窗就問一次 (共用的串流可能在別的視窗停住)；登入畫面另外定時問 */
function useBuildCheck(stale: boolean): void {
  useEffect(() => {
    if (stale) return;
    const check = () => {
      if (document.visibilityState === "visible" && checkDue(Date.now())) void reachable();
    };
    check();
    const id = window.setInterval(() => !canStream() && check(), CHECK_MS);
    document.addEventListener("visibilitychange", check);
    window.addEventListener("focus", check);
    return () => {
      window.clearInterval(id);
      document.removeEventListener("visibilitychange", check);
      window.removeEventListener("focus", check);
    };
  }, [stale]);
}

export function StaleBar() {
  const stale = useStale();
  useBuildCheck(stale);
  const [ask, setAsk] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [down, setDown] = useState(false);
  const bar = useRef<HTMLDivElement>(null);
  if (!stale) return null;
  const start = async () => {
    if (busy) return;
    setBusy(true);
    // uran 沒有回應時不離開：否則停在瀏覽器的錯誤頁，草稿也留在那裡
    const up = await reachable();
    setBusy(false);
    setDown(!up);
    // 等待時 session 到期：頁面藏在重新登入的畫面後面，不在上面開看不到的確認
    if (!up || bar.current?.checkVisibility() !== true) return;
    // 只試放不放得下；真的暫存在離開頁面時
    const kept = stashDrafts();
    dropStash();
    const loss = lossText(atRisk(), kept, activeWrites());
    if (loss === null) reload();
    else setAsk(loss);
  };
  return (
    <>
      <div ref={bar} className="stale-bar" role="status">
        <Icon name="refresh" size={14} />
        {down ? "uran 沒有回應，稍後再重新整理" : "這是舊版畫面，請重新整理"}
        <Btn primary className="sm" busy={busy} onClick={() => void start()}>
          重新整理
        </Btn>
      </div>
      <Confirm
        message={ask}
        title="重新整理"
        confirmLabel="仍要重新整理"
        danger
        onCancel={() => setAsk(null)}
        onConfirm={() => {
          setAsk(null);
          reload();
        }}
      />
    </>
  );
}
