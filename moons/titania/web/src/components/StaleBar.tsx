// 這個分頁的前端是舊版 (lib/build)：提示重新載入。留言與對話的草稿帶到新的頁面，其他未儲存的修改先確認放棄。

import { useRef, useState } from "react";
import { activeWrites, reachable } from "../api/client";
import { useStale } from "../lib/build";
import { dropStash, stashDrafts, stashOnReload } from "../lib/chatDrafts";
import { allowReload, unsavedCount, volatileCount } from "../lib/unsaved";
import { Icon } from "./Icon";
import { Btn, Confirm } from "./ui";

/** 重新載入前要確認的事；沒有時為 null。`writes`：還沒收到結果的寫入 (可能沒送到，也可能已完成) */
export function lossText(unsaved: number, kept: boolean, writes: number): string | null {
  if (writes > 0) return `還有 ${writes} 個操作在進行，現在重新載入可能中斷，正在送出的內容${unsaved > 0 || !kept ? "與未儲存的變更" : ""}不會保留。仍要重新載入？`;
  const lost = [unsaved > 0 ? `${unsaved} 項未儲存的變更` : "", kept ? "" : "留言與對話的草稿"].filter(Boolean).join("與");
  return lost === "" ? null : `放棄${unsaved > 0 ? " " : ""}${lost}？`;
}

/** 重新載入會失去的項數。開著的對話框一定算 (填到一半的欄位、還沒回答的警告)，重新登入的除外 */
function atRisk(): number {
  const dialog = document.querySelector("dialog[open]:not(.relogin)") !== null;
  return Math.max(unsavedCount() + volatileCount(), dialog ? 1 : 0);
}

function reload(): void {
  stashOnReload();
  // 沒有未儲存的修改時沒有 beforeunload 的詢問，不留下標記
  if (unsavedCount() > 0) allowReload();
  window.location.reload();
}

export function StaleBar() {
  const stale = useStale();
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
        {down ? "uran 沒有回應，稍後再重新載入" : "uran 已更新，這個頁面是舊版"}
        <Btn className="sm" busy={busy} onClick={() => void start()}>
          重新載入
        </Btn>
      </div>
      <Confirm
        message={ask}
        title="重新載入"
        confirmLabel="仍要重新載入"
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
