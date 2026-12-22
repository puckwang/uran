// render 的例外只影響這一塊：顯示錯誤與「重新載入」，不讓整個畫面空白 (例如更新 uran 後舊分頁讀到形狀不同的回應)

import { Component, type ReactNode } from "react";
import { clean } from "../lib/text";
import { BadText, Btn, Tip } from "./ui";

interface Props {
  children: ReactNode;
  /** 改變時 (例如換頁) 再試一次 */
  resetKey?: unknown;
}

export class ErrorBoundary extends Component<Props, { error: string | null }> {
  override state: { error: string | null } = { error: null };

  static getDerivedStateFromError(e: unknown) {
    return { error: e instanceof Error ? e.message : String(e) };
  }

  override componentDidUpdate(prev: Props) {
    if (this.state.error !== null && !Object.is(prev.resetKey, this.props.resetKey)) this.setState({ error: null });
  }

  override render() {
    if (this.state.error === null) return this.props.children;
    return (
      <div className="crash" role="alert">
        <p>
          <BadText>畫面發生錯誤</BadText> <Tip tone="bad" text={`剛更新 uran 時，重新載入通常就會恢復。原因：${clean(this.state.error)}`} />
        </p>
        <Btn primary onClick={() => window.location.reload()}>
          重新載入
        </Btn>
      </div>
    );
  }
}
