// 核准與拒絕的按鈕：各處的順序相同 (拒絕在前、核准在後)
import { Btn } from "./ui";
import type { Verb } from "../lib/useDecide";

/** `deciding`：送出中的是哪一個；`paused`：暫時停用 (保留焦點) */
export function DecideButtons({ label = "核准", small = false, deciding, paused, disabled, onDecide }: { label?: string; small?: boolean; deciding: Verb | null; paused: boolean; disabled: boolean; onDecide: (v: Verb) => void }) {
  return (
    <>
      <Btn className={small ? "danger sm" : "danger"} busy={deciding === "deny"} paused={paused} disabled={disabled} onClick={() => onDecide("deny")}>
        拒絕
      </Btn>
      <Btn success className={small ? "sm" : undefined} busy={deciding === "approve"} paused={paused} disabled={disabled} onClick={() => onDecide("approve")}>
        {label}
      </Btn>
    </>
  );
}
