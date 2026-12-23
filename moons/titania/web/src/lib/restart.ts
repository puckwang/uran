// 套用設定並重啟 (docs/web/README.md「重啟」)：依狀態決定顯示什麼
import type { RestartView } from "../api/types";

/** 重啟失敗的原因顯示多久 */
const FAILED_MS = 60 * 60 * 1000;

export type RestartBar =
  | { kind: "needed"; text: string; error: string | null }
  | { kind: "waiting"; text: string }
  | { kind: "running"; text: string }
  /** 設定已套用，但重啟沒有完成 (例如一個環境的容器沒有啟動) */
  | { kind: "failed"; error: string };

export function restartBar(v: RestartView | null, now: number = Date.now()): RestartBar | null {
  if (!v) return null;
  if (v.phase === "running") return { kind: "running", text: "重啟中：WebUI 會短暫斷線，要重建 image 時需要幾分鐘" };
  if (v.phase === "waiting") return { kind: "waiting", text: v.turns > 0 ? `等 ${v.turns} 個執行中的回合結束後重啟，期間不開始新的回合` : "即將重啟" };
  const failed = v.last && v.last.error !== null && now - v.last.at_ms < FAILED_MS ? v.last.error : null;
  if (v.needed) return { kind: "needed", text: "有設定要重啟才會生效", error: failed };
  return failed === null ? null : { kind: "failed", error: failed };
}

/** 確認對話框列出的影響 */
export function restartEffects(v: RestartView): string[] {
  return [
    v.turns > 0 ? `有 ${v.turns} 個回合在執行 (對話、Thread、任務)。立即重啟會中斷它們與正在送出的 GitLab 更新，回合標為失敗，不會自動重跑` : "目前沒有執行中的回合",
    v.web
      ? "WebUI 的開關、網址、帳號或密碼有變更：這個頁面不會自動恢復，重啟後以新的設定重新登入"
      : v.services
        ? "WebUI 要重新登入"
        : "WebUI 會短暫斷線，之後自動恢復",
    ...(v.services ? ["這次會重建所有服務：開著的 session 暫時不能連外"] : []),
    "暫時的轉送、主對話排定的代核准、詢問時選的暫時允許會取消；開著的 uran agent session 不會中斷",
    "設定影響環境容器時會重建容器，uran-bg 在其中執行的程式會停止 (有 session 的等結束後)",
  ];
}

/** 重啟在這個畫面上進行過，而且剛成功 (設定改回原樣而取消時，last 仍是更早的那次) */
export const restarted = (before: RestartView | null, v: RestartView): boolean =>
  before !== null && before.phase !== "idle" && v.phase === "idle" && !v.needed && v.last?.error === null && v.last.at_ms > (before.last?.at_ms ?? 0);
