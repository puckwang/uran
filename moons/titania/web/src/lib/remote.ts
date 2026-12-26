// 遠端控制 (docs/web/screens.md 的 Agent 頁)：狀態的文字與要使用者做的事。

import type { RemoteView } from "../api/types";
import type { Tone } from "../components/ui";

export const REMOTE_HELP = "用手機的 Claude app 或 claude.ai/code，對這個 Agent 開對話，不必留著終端機。\n要核准的仍在 uran 決定。遠端的對話在這裡只能看，要接著聊請在 Claude 開啟。\n開著時 Mac 不會自動休眠，闔上筆電仍會。可用設定的「工作中不休眠」關閉。";

/** 開啟的後果 (規範 B5：選了才直接顯示) */
export const REMOTE_RISK = "對話與 tool 結果會存到 Anthropic 的伺服器";

export interface RemoteStep {
  tone: Tone;
  text: string;
  /** 要在主機的終端機執行的指令，與執行後要做的事 */
  command?: string;
  then?: string;
}

const RETRY: RemoteStep = { tone: "bad", text: "連不上，稍後自動重試" };

/** 狀態 → 顯示；不認得的狀態 (較新的 core) 當作啟動中 */
export function remoteStep(name: string, state: string): RemoteStep {
  switch (state) {
    case "on":
      return { tone: "ok", text: "可以連線" };
    case "login":
      return { tone: "warn", text: "要先登入 Claude", command: `uran agent ${name}`, then: "輸入 /login 登入。完成後 1 分鐘內自動開始。" };
    case "setup":
      return { tone: "warn", text: "要先確認一次", command: `uran agent ${name} --remote`, then: "回答問題後按 Ctrl+C。1 分鐘內自動開始。" };
    case "terminal":
      return { tone: "run", text: "已在終端機開著" };
    case "disabled":
      return { tone: "off", text: "設定已關閉" };
    case "retry":
      return RETRY;
    default:
      return { tone: "run", text: "啟動中" };
  }
}

const HOME = "https://claude.ai/code";

/** 在 Claude 開啟的連結；網址來自容器，不是 claude.ai/code 的一律改用首頁 */
export function remoteHref(url: RemoteView["url"]): string {
  return url && /^https:\/\/claude\.ai\/code(?:[/?][A-Za-z0-9/?=&_-]*)?$/.test(url) ? url : HOME;
}
