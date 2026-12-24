// 核准與拒絕的按鈕：各處的順序與顏色相同 (拒絕在前、核准在後；中性色，高風險的核准為紅框)
import { Btn } from "./ui";
import type { Verb } from "../lib/useDecide";

/** `deciding`：送出中的是哪一個；`paused`：暫時停用 (保留焦點)；`unread`：內容還沒讀到，只能拒絕 */
export function DecideButtons({ label = "核准", small = false, high, deciding, paused = false, disabled, unread = false, onDecide }: { label?: string; small?: boolean; high: boolean; deciding: Verb | null; paused?: boolean; disabled: boolean; unread?: boolean; onDecide: (v: Verb) => void }) {
  const size = small ? " sm" : "";
  return (
    <>
      <Btn className={size.trim()} busy={deciding === "deny"} paused={paused} disabled={disabled} onClick={() => onDecide("deny")}>
        拒絕
      </Btn>
      <Btn className={(high ? "allow high" : "allow") + size} busy={deciding === "approve"} paused={paused} disabled={disabled || unread} onClick={() => onDecide("approve")}>
        {label}
      </Btn>
    </>
  );
}
