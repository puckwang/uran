// 送出中與沒送出的訊息 (lib/outbox；docs/web/components.md「送出中的訊息」)

import { useAttachments } from "../lib/attachments";
import { errorText, maybeApplied } from "../lib/coreText";
import { filesOf, type Outgoing } from "../lib/outbox";
import { clean } from "../lib/text";
import { Icon } from "./Icon";
import { ReplyQuote } from "./Reply";
import { Btn, CopyButton, Tip, Txt } from "./ui";
import { RefText } from "./RefText";

/**
 * 訊息旁的標示。`sending`：同步圖示，core 收下後不顯示；`held`：對方暫時收不到 (例如那台主機斷線)，連上後自動送；
 * `failed`：沒送出，操作另外放 (OutgoingActions)。`why` 為原因
 */
export function SendMark({ state, why }: { state: "sending" | "held" | "failed"; why?: string }) {
  if (state === "failed") return <Tip tone="bad" text={why ?? "沒有送出"} />;
  if (state === "held")
    return (
      <span className="send-mark" role="img" aria-label="還沒送出" title={why ?? "還沒送出，連上後自動送"}>
        <Icon name="clock" size={14} />
      </span>
    );
  return (
    <span className="send-mark spin" role="img" aria-label="送出中" title={why ?? "送出中"}>
      <Icon name="refresh" size={14} />
    </span>
  );
}

export interface OutgoingDo {
  onRetry: (id: string) => void;
  /** 取回輸入框 */
  onTake: (id: string) => void;
}

/** 沒送出的原因。重試用同一個編號，不會重複：不必先重新整理確認 */
export function whyText(error: string): string {
  if (error === "uran core is not connected") return "沒有連上 uran core";
  if (maybeApplied(error)) return "沒有收到回應。可以重試，不會重複送出";
  return errorText(error) ?? error;
}

const markOf = (x: Outgoing) => (x.state === "failed" ? "failed" : "sending");

/** 沒送出：重試、取回；還沒交給伺服器 (上傳中、排在前一則後面)：取回 */
export function OutgoingActions({ x, onRetry, onTake }: { x: Outgoing } & OutgoingDo) {
  if (x.state === "sending" || x.state === "sent") return null;
  return (
    <>
      {x.state === "failed" && (
        <Btn className="sm" onClick={() => onRetry(x.id)}>
          重試
        </Btn>
      )}
      <Btn className="sm" title="放回輸入框" onClick={() => onTake(x.id)}>
        取回
      </Btn>
    </>
  );
}

/** 附加的檔案：檔名，上傳中顯示進度 */
export function OutgoingFiles({ id }: { id: string }) {
  const files = useAttachments(filesOf(id));
  if (files.length === 0) return null;
  return (
    <span className="ch-out-files">
      {files.map((f) => (
        <span key={f.key}>
          {f.preview !== null ? <img src={f.preview} alt="" /> : <Icon name="doc" size={14} />}
          {clean(f.name)}
          {f.progress !== null && ` ${Math.round(f.progress * 100)}%`}
        </span>
      ))}
    </span>
  );
}

/** 對話裡的一則：位置、大小和送到之後相同，被取代時不跳動 */
export function OutgoingBubble({ x, className = "ch-bubble", ...act }: { x: Outgoing; className?: string } & OutgoingDo) {
  const failed = x.state === "failed";
  return (
    <div className="ch-out">
      {x.reply && <ReplyQuote to={x.reply} />}
      <div className="ch-out-b">
        <SendMark state={markOf(x)} why={x.error === null ? undefined : whyText(x.error)} />
        <div className={className}>
          <OutgoingFiles id={x.id} />
          {x.text !== "" && <RefText value={x.text} />}
        </div>
      </div>
      {failed && (
        <span className="ch-out-e" role="alert">
          沒有送出：
          <Txt value={whyText(x.error ?? "")} />
        </span>
      )}
      <span className="ch-copy">
        <OutgoingActions x={x} {...act} />
        {!failed && x.text !== "" && <CopyButton text={x.text} label="訊息" />}
      </span>
    </div>
  );
}
