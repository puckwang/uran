import { useEffect } from "react";
import { cancelLeave, discardUnsaved, useLeaving } from "../lib/unsaved";
import { Confirm } from "./ui";

/** 有未儲存的修改時：換頁前確認，關閉或重新整理頁面由瀏覽器提醒 */
export function LeaveGuard() {
  const { to, count } = useLeaving();
  const dirty = count > 0;
  useEffect(() => {
    if (!dirty) return;
    const warn = (e: BeforeUnloadEvent) => e.preventDefault();
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);
  return (
    <Confirm
      message={to === null ? null : `放棄 ${count} 項未儲存的變更？`}
      title="離開這一頁"
      confirmLabel="放棄變更"
      danger
      onCancel={cancelLeave}
      onConfirm={() => {
        discardUnsaved();
        // 取代原本留下的那筆紀錄 (lib/router 的 useRoute)
        if (to !== null) window.location.replace(to);
      }}
    />
  );
}
