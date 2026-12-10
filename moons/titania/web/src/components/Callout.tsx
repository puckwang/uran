// 頁面上的提示框 (同 GitHub Markdown 的 alert：左側色條、標題列的圖示與種類)。
// 說明文字原則上放在說明 icon；這個元件只用於條款風險這類要一直看得到的提示 (moons/titania/CLAUDE.md 的例外)。

import type { ReactNode } from "react";
import { Icon, type IconName } from "./Icon";

export type CalloutKind = "note" | "warning" | "caution";

const META: Record<CalloutKind, { label: string; icon: IconName }> = {
  note: { label: "說明", icon: "info" },
  warning: { label: "注意", icon: "alert" },
  caution: { label: "警告", icon: "stop" },
};

/** `caution` 以 role="alert" 讓螢幕閱讀器讀出；其他為 note */
export function Callout({ kind, children, actions }: { kind: CalloutKind; children: ReactNode; actions?: ReactNode }) {
  const m = META[kind];
  return (
    <div className={`callout callout-${kind}`} role={kind === "caution" ? "alert" : "note"}>
      <p className="callout-t">
        <Icon name={m.icon} size={16} />
        {m.label}
      </p>
      <div className="callout-b">{children}</div>
      {actions && <div className="callout-a">{actions}</div>}
    </div>
  );
}
