import { useEffect } from "react";
import { cancelLeave, confirmLeave, takeReload, useLeaving } from "../lib/unsaved";
import { Confirm } from "./ui";

/** `paused`：重新登入的畫面開著時先不問 (登入後再問)。有未儲存的修改時：換頁前確認，關閉或重新整理頁面由瀏覽器提醒 */
export function LeaveGuard({ paused = false }: { paused?: boolean }) {
  const { to, count } = useLeaving();
  const dirty = count > 0;
  useEffect(() => {
    if (!dirty) return;
    const warn = (e: BeforeUnloadEvent) => {
      if (!takeReload()) e.preventDefault();
    };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);
  return (
    <Confirm
      message={to === null || paused ? null : `放棄 ${count} 項未儲存的變更？`}
      title="離開這一頁"
      confirmLabel="放棄變更"
      danger
      onCancel={cancelLeave}
      onConfirm={confirmLeave}
    />
  );
}
