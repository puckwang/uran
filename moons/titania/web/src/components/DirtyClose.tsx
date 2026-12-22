// 對話框有還沒送出的內容時：按 Esc、× 或取消先問，換頁、重新整理前也先問 (lib/unsaved)

import { useState, type ReactNode } from "react";
import { useUnsaved } from "../lib/unsaved";
import { Confirm } from "./ui";

/**
 * `dirty`：改過內容；`onClose`：真的關閉。
 * 回傳 close (給 Dialog 的 onClose 與取消鈕) 與 ask (放在 Dialog 旁邊的確認框)
 */
export function useDirtyClose({ dirty, title, onClose }: { dirty: boolean; title: string; onClose: () => void }): { close: () => void; ask: ReactNode } {
  useUnsaved(dirty ? 1 : 0);
  const [leaving, setLeaving] = useState(false);
  // 詢問期間內容已送出 (例如送出中按了 Esc)
  if (leaving && !dirty) setLeaving(false);
  return {
    close: () => (dirty ? setLeaving(true) : onClose()),
    ask: (
      <Confirm
        message={leaving ? "放棄這次的修改？" : null}
        title={title}
        confirmLabel="放棄修改"
        danger
        onCancel={() => setLeaving(false)}
        onConfirm={() => {
          setLeaving(false);
          onClose();
        }}
      />
    ),
  };
}
