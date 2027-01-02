// 核准的風險分級 (依 core 的動作名稱) 與摘要的折疊

import { hostKey } from "./hostScope";
import type { ApprovalView, NoticeView } from "../api/types";
import type { IconName } from "../components/Icon";
import { parseIso } from "./format";

export type Risk = "high" | "medium" | "low";

export interface RiskInfo {
  risk: Risk;
  /** 風險的原因：核准後會怎樣，一到兩句口語 (固定的中文，不含伺服器的文字) */
  reason: string;
  icon: IconName;
  /** 不可信的內容 (agent 要讀不可信使用者寫的內容) */
  untrusted: boolean;
}

const ICON: Record<Risk, IconName> = { high: "alert", medium: "info", low: "shield" };
export const RISK_TEXT: Record<Risk, string> = { high: "高風險", medium: "中風險", low: "低風險" };

/** 動作 (core 的固定名稱) → 風險；摘要含 FORCE PUSH 時為高風險 */
export function approvalRisk(action: string, summary = ""): RiskInfo {
  const a = action.toLowerCase();
  const info = (risk: Risk, reason: string, untrusted = false): RiskInfo => ({ risk, reason, icon: ICON[risk], untrusted });
  if (a.includes("untrusted")) return info("high", "這個任務是不受信任的人寫的，可能藏有惡意指示。", true);
  if (a.includes("force") || summary.startsWith("FORCE PUSH")) return info("high", "會覆寫遠端分支，原有的 commit 可能會不見。");
  if (a === "push ci" || (a.includes("ci") && a.includes("push"))) return info("high", "推送後可能會跑 CI，CI 拿得到專案的 CI 變數。");
  if (a === "gitlab merge") return info("high", "合併後收不回，只能另外 revert。");
  if (a.includes("approve") || a.includes("merge")) return info("high", "Bot 的 approve 也算數，會影響 MR 能不能合併。");
  if (a.includes("forward")) return info("high", "這個 port 會一直開著，直到你在環境頁移除。");
  if (a === "setting") return /; (?:LOOSENS|WARNING): /.test(summary) ? info("high", "會放寬 uran 的限制，或影響 uran 運作。") : info("medium", "會改變 uran 的設定。");
  if (a === "lesson") return info("medium", "這個 Agent 之後的每個 session 都會照著做。");
  if (a === "tidy lessons") return info("medium", "這個 Agent 之後的每個 session 都會讀到，而且 CLAUDE.md 它自己也能改。");
  if (a === "flow") return info("medium", "會同時用到好幾個 Agent，用量比一段對話多。");
  if (a === "edit flow") return /; LOOSENS: .*(?:changes your step|can go on without your step) "/.test(summary.split("\n")[0]!) ? info("high", "由你把關的步驟會變，之後可能不經過你就繼續。") : info("medium", "會改變流程由誰做、做幾次，或誰能改它。");
  if (a === "package") return info("medium", "套件會在 Agent 的環境裡執行程式碼。沒看過的套件，先查來源再核准。");
  if (a === "learn") return info("high", "期間所有 Agent 都能安裝任何套件，包含惡意的。");
  if (a === "component") return info("medium", "會從官方 image 下載並安裝。");
  if (a === "related mrs") return info("medium", "Agent 除了原本的任務，還會接手這些 MR。");
  if (a === "read mr") return info("medium", "這個 MR 不在你設定的 GitLab 範圍內。");
  if (a === "claim") return info("medium", "任務沒有指派給這個 Agent，或內容不受信任，所以先問你。");
  if (a === "transfer") return info("medium", "核准後由另一個 Agent 處理這個任務。");
  if (a.includes("large mr")) return info("medium", "變更的檔案很多，審查會多花時間與用量。");
  if (a === "reply" || a === "comment" || a === "gitlab comment") return info("medium", "會以 bot 的身分發到 GitLab，誰看得到依你的留言設定。");
  if (a === "tool scan") return info("medium", "內容符合你的掃描規則，或 Agent 剛讀到疑似指示；核准後會照原樣送出。");
  if (a === "github create_mr") return summary.includes(" wants to open a PUBLIC ") ? info("high", "這個 repo 是公開的，PR 的標題與描述所有人都看得到。") : info("medium", "會以你的 GitHub App 身分開 PR，看得到這個 repo 的人都看得到。");
  if (a === "gitlab create_mr" || a === "gitlab mr_update" || a === "gitlab issue_update" || a === "label") return info("medium", "Bot 會修改 GitLab，看得到這個專案的人都看得到。");
  if (a === "gitlab pipeline") return info("medium", "會以 bot 的身分執行這個 MR 的 CI，用掉 CI 額度；CI 有自動部署時也會跟著執行。手動 job 不會執行。");
  if (a === "ask") return info("low", "只是問你的意見，不會執行任何操作。");
  return info("low", "uran 沒有把這個操作列為中、高風險。");
}

/** 動作 (core 的固定名稱) → 畫面上的名稱、類型 icon 與較長的說明；不認得的照原樣 (呼叫端經 clean 顯示) */
const ACTIONS: Record<string, { label: string; icon: IconName; hint?: string }> = {
  "push ci": { label: "Push", icon: "push", hint: "這些情況會先問你：改到 CI、第一次推送、變更很多、force push、推到別人的分支、有 commit 無法檢查秘密、內容和 uran 設定的秘密相同、repo 是公開的、有套件的授權要你核准。" },
  approve: { label: "核准 MR", icon: "check" },
  "review approve": { label: "核准 MR", icon: "check" },
  "review unapprove": { label: "撤回核准 MR", icon: "check" },
  "gitlab clone": { label: "Clone 專案", icon: "branch", hint: "Agent 會把這個專案抓進工作目錄。" },
  "gitlab create_mr": { label: "開 MR", icon: "mr" },
  "github clone": { label: "Clone 專案", icon: "branch", hint: "Agent 會把這個專案抓進工作目錄。" },
  "github create_mr": { label: "開 PR", icon: "mr" },
  "gitlab pipeline": { label: "執行 pipeline", icon: "play" },
  "gitlab mr_update": { label: "修改 MR", icon: "mr" },
  "gitlab merge": { label: "合併 MR", icon: "mr", hint: "核准只對這個 commit 有效，之後有新的 push 要重新核准。" },
  "gitlab issue_update": { label: "修改 Issue", icon: "edit" },
  label: { label: "改 label", icon: "edit" },
  "gitlab comment": { label: "GitLab 留言", icon: "chat" },
  "tool scan": { label: "內容掃描", icon: "search", hint: "核准只對這份內容有效，改過要重新核准。規則在「設定 → 內容掃描」。\n因為讀到疑似指示而詢問的，確認沒問題後可在對話按「解除」。" },
  "related mrs": { label: "相關 MR", icon: "mr" },
  claim: { label: "接手任務", icon: "hand" },
  transfer: { label: "轉移任務", icon: "next" },
  "read mr": { label: "讀取範圍外的 MR", icon: "mr" },
  "review large MR": { label: "審查大 MR", icon: "mr", hint: "核准後才開始審查。" },
  package: { label: "套件申請", icon: "box" },
  learn: { label: "學習模式申請", icon: "box", hint: "核准後開始計時，時間到自動恢復阻擋，也可以在「設定 → 套件白名單」提早結束。\n結束後由你勾選哪些套件加入白名單。" },
  component: { label: "環境元件申請", icon: "box", hint: "在背景安裝，不用重建 image。" },
  forward: { label: "轉送申請", icon: "link" },
  setting: { label: "設定變更", icon: "edit", hint: "核准後由 uran 寫入設定。" },
  lesson: { label: "自我檢討", icon: "edit", hint: "核准後從下一個 session 開始讀到，可以在 Agent 頁的 CLAUDE.md 移除。" },
  "tidy lessons": { label: "整理檢討", icon: "edit", hint: "核准後由 uran 寫入 CLAUDE.md，並移除整理過的檢討。下一個 session 生效。" },
  flow: { label: "執行流程", icon: "flow", hint: "核准後開始，進度會顯示在提出的那段對話。" },
  "edit flow": { label: "改流程", icon: "flow", hint: "核准後由 uran 改好。存起來的流程可以在流程頁還原。" },
  "auto untrusted": { label: "不受信任的任務交給 Auto", icon: "bot" },
  "continue agent chain": { label: "繼續任務鏈", icon: "branch", hint: "Bot 的留言又觸發 bot，層數超過上限，所以先問你。" },
  comment: { label: "GitLab 留言", icon: "chat" },
  reply: { label: "回覆審查", icon: "edit", hint: "核准前可以預覽和修改。" },
  ask: { label: "Agent 的提問", icon: "chat", hint: "核准代表同意，拒絕代表不同意。" },
};

/** 動作的名稱 (中文)；不認得的回原字串 */
export function actionLabel(action: string): string {
  return Object.hasOwn(ACTIONS, action) ? ACTIONS[action]!.label : action;
}

/** 動作的類型 icon；不認得的用風險的 icon */
export function actionIcon(action: string, summary = ""): IconName {
  return Object.hasOwn(ACTIONS, action) ? ACTIONS[action]!.icon : approvalRisk(action, summary).icon;
}

/** 動作的較長說明；沒有時為 undefined */
export function actionHint(action: string): string | undefined {
  return Object.hasOwn(ACTIONS, action) ? ACTIONS[action]!.hint : undefined;
}

/** 關聯的任務：0 (沒有任務) 時為 null */
export function approvalTask(taskId: number): number | null {
  return Number.isInteger(taskId) && taskId > 0 ? taskId : null;
}

/** 前 n 行與是否還有更多 */
export function firstLines(text: string, n: number): { head: string; more: boolean } {
  const lines = text.split("\n");
  return { head: lines.slice(0, n).join("\n"), more: lines.length > n };
}

/** 同一個任務的核准分組：依第一次出現的順序；沒有任務的各自一組 */
export function groupByTask<T extends { id: number; task_id: number; host?: string }>(rows: readonly T[]): { task: number | null; items: T[] }[] {
  const out: { task: number | null; items: T[] }[] = [];
  const byTask = new Map<string, { task: number | null; items: T[] }>();
  for (const r of rows) {
    const t = approvalTask(r.task_id);
    if (t === null) {
      out.push({ task: null, items: [r] });
      continue;
    }
    const g = byTask.get(hostKey(r.host, t));
    if (g) g.items.push(r);
    else {
      const n = { task: t, items: [r] };
      byTask.set(hostKey(r.host, t), n);
      out.push(n);
    }
  }
  return out;
}

/** 主對話正在決定的請求旁的說明 */
export const WITH_PARENT = "主對話決定中，你也可以先決定";

/** 要你決定的：主對話正在決定的不算 (它不決定時才列出) */
export const yours = <T extends Pick<ApprovalView, "with_parent">>(list: readonly T[]): T[] => list.filter((a) => a.with_parent !== true);

/** 待辦頁列出的：要你決定的，與以 `#<編號>` 指名的那一筆 (由 Thread 的「自己決定」開啟) */
export const listedApprovals = <T extends Pick<ApprovalView, "with_parent" | "id">>(list: readonly T[], q: string): T[] => list.filter((a) => a.with_parent !== true || q.trim() === `#${a.id}`);

/** 這段 Thread 請求的、主對話正在決定的核准 */
export const withParent = (list: readonly ApprovalView[] | null | undefined, chat: string): ApprovalView[] => (list ?? []).filter((a) => a.with_parent === true && a.status === "pending" && a.chat === chat);

/** 對話中顯示的待核准：這個 Agent 的、要你決定的、狀態為 pending，舊的在前 (先到期的先處理) */
export function chatApprovals(list: readonly ApprovalView[] | null | undefined, agent: string): ApprovalView[] {
  return yours(list ?? []).filter((a) => a.agent === agent && a.status === "pending").sort((a, b) => a.id - b.id);
}

/** 主對話核准後多久生效 (core 寫在通知的結尾)；讀不出來時為預設的 30 秒。只用於沒有 `due_ms` 的舊資料 */
function parentDelayMs(text: string): number {
  const m = / — runs in ([0-9]{1,3}) s unless you cancel$/.exec(text);
  return m ? Number(m[1]) * 1000 : 30_000;
}

/** 主對話的核准生效的時間 (epoch ms)，之前可取消；不會自動生效時為 null */
export function parentDueMs(n: NoticeView, now: number): number | null {
  return n.due_ms !== undefined ? n.due_ms : (parseIso(n.created) ?? now) + parentDelayMs(n.text);
}

/** 過了生效時間再等這麼久仍待核准，就是沒有自動核准 (含 daemon 重啟；輪詢與時鐘的誤差) */
const PARENT_SLACK_MS = 30_000;

const parentPending = (n: NoticeView) => n.kind === "parent" && n.approval_status === "pending" && n.approval_id !== undefined;
const waited = (n: NoticeView, now: number) => {
  const due = parentDueMs(n, now);
  return due === null || now > due + PARENT_SLACK_MS;
};

/** 還能取消主對話的核准 */
export const noticeCancelable = (n: NoticeView, now: number): boolean => parentPending(n) && !waited(n, now);
/** 主對話核准了但沒有生效：留給使用者決定 */
export const noticeStale = (n: NoticeView, now: number): boolean => parentPending(n) && waited(n, now);

/** 左右並排的主對話與 Thread 是同一個 Agent 時各顯示各的：Thread 的任務的核准在 Thread，其他在主對話 (不重複顯示同一筆) */
export function paneApprovals(rows: readonly ApprovalView[], agent: string, side: boolean, beside: { agent: string; task_id: number | null } | null, own: number | null): ApprovalView[] {
  if (beside === null || beside.agent !== agent) return [...rows];
  const thread = side ? own : beside.task_id;
  return rows.filter((a) => (approvalTask(a.task_id) !== null && a.task_id === thread) === side);
}
