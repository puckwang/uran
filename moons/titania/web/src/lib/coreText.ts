// core 的代碼與英文訊息 → 中文：主機稽核的事件、MCP tool、任務回合的結果、操作失敗的訊息。
// 只翻譯認得的 (整句比對)；不認得的照原文 (清洗後)。畫面上原文放 title 或「展開」。

import { actionLabel } from "./approvals";
import { changeList, loosenText } from "./flowChange";
import { heldText, resultNotice, scanNotice } from "./scan";
import { HERE } from "./hostScope";

const lookup = (table: Record<string, string>, v: string): string | null => (Object.hasOwn(table, v) ? table[v]! : null);

// ---------------------------------------------------------------- 主機稽核的事件

const HOST_EVENT: Record<string, string> = {
  settings_changed: "設定變更",
  host_forward: "其他主機的操作",
  task: "任務",
  task_added: "新增任務",
  decoy: "誘餌檔",
  cleanup: "清理快取與暫存檔",
  chat: "對話",
  notify: "Agent 發的通知",
  confirmation: "待追認",
  claude_marketplace_remove: "移除 Marketplace",
  claude_gitlab_fetch: "從 GitLab 取得 Claude 設定",
  claude_github_fetch: "從 GitHub 取得 Claude 設定",
  web_view: "查看",
  web_view_suppressed: "查看 (超過上限，未逐筆記錄)",
  web_session_suppressed: "Session 事件 (超過上限，未逐筆記錄)",
  web_events_suppressed: "WebUI 事件 (超過上限，未逐筆記錄)",
};

/** 主機稽核的事件代碼 → 中文；不認得的為 null (照原文) */
export const hostEventLabel = (event: string): string | null => lookup(HOST_EVENT, event);

/** 有中文名稱的事件代碼 (篩選的選項) */
export const HOST_EVENTS: readonly string[] = Object.keys(HOST_EVENT);

// ---------------------------------------------------------------- MCP tool

const MCP_PREFIX = "mcp__uran__";

const TOOL: Record<string, string> = {
  list_tasks: "任務清單",
  claim_task: "claim 任務",
  complete_task: "完成任務",
  ask_human: "提問",
  request_human_takeover: "交給人處理",
  list_agents: "Agent 清單",
  transfer_task: "轉移任務",
  checklist: "Review checklist",
  checkout: "取得 MR／Issue",
  fetch_discussion: "讀取討論",
  read_threads: "討論串",
  mr_versions: "MR 版本",
  read_reports: "Pipeline 報告與 log",
  read_images: "讀取圖片",
  run_pipeline: "執行 pipeline",
  read_mr: "讀取 MR",
  read_issue: "讀取 Issue",
  search_code: "搜尋程式碼",
  gitlab_list: "GitLab 清單",
  clone: "Clone",
  link_repo: "登記 repo",
  push: "Push",
  create_mr: "建立 MR",
  comment: "留言",
  propose_reply: "提出回覆",
  comment_on: "對 MR／Issue 留言",
  label_on: "改 MR／Issue 的 label",
  merge_mr: "合併 MR",
  review: "審查",
  resolve_thread: "解決討論串",
  issue_update: "更新 Issue",
  mr_update: "設定 reviewer",
  request_related_mrs: "一併處理 MR",
  request_approval: "請求同意",
  approval_status: "查核准結果",
  request_package: "申請套件",
  request_learn_mode: "申請學習模式",
  request_component: "申請環境元件",
  request_forward: "申請轉送",
  propose_setting: "提出設定變更",
  propose_lesson: "提出檢討",
  tidy_lessons: "整理檢討到 CLAUDE.md",
  uran_info: "查 uran 的狀態",
  wait_approval: "等待核准",
  fetch_repo: "更新 repo 的 mirror",
  draft_issue: "擬 Issue 草稿",
  spawn_thread: "開 Thread",
  message_thread: "傳訊息給 Thread",
  stop_thread: "停止 Thread",
  read_thread: "讀取 Thread",
  list_threads: "Thread 清單",
  close_thread: "封存 Thread",
  list_peers: "其他 Thread",
  send_peer: "傳訊息給其他 Thread",
  read_peers: "讀取其他 Thread 的訊息",
  scan_packages: "檢查套件",
  fetch_files: "取其他主機的檔案",
  share_server: "分享 server",
  share_files: "交接檔案",
  list_handoffs: "收到的檔案",
  read_topic: "讀取話題",
  mention_agent: "@ 別的 Agent",
  report: "回報進度",
  approve_request: "代為核准",
  set_title: "改標題",
  show_browser: "打開瀏覽器畫面",
  show_artifact: "顯示 Artifact",
  show_site: "顯示專案網站",
  notify_user: "發通知",
  schedule: "排程",
  flow_result: "交出步驟的結果",
  start_flow: "提出執行流程",
  edit_flow: "改流程",
  confirm_later: "記下待追認",
  tune_self: "調整自己的設定",
  resume_after_reset: "預約配額重置後續跑",
  usage_report: "用量報告",
  permission_prompt: "權限詢問",
};

/** tool 名稱 → 中文短名 (uran 的 MCP tool，可帶 `mcp__uran__`)；其他 tool (Bash、Edit…) 為 null */
export function toolLabel(name: string): string | null {
  const short = name.startsWith(MCP_PREFIX) ? name.slice(MCP_PREFIX.length) : name;
  return lookup(TOOL, short);
}

// ---------------------------------------------------------------- 任務回合的結果

const AGENT = "([a-z][a-z0-9-]{0,31})";
/** 對象是去掉 `task: ` (舊紀錄為 `auto: `) 前綴後的整句；字串在 core 的 task_run.rs、chat.rs、web_chats.rs、threads.rs (tests/coreText.test.ts 直接比對) */
const REASON: [RegExp, (m: RegExpExecArray) => string][] = [
  [/^timed out after ([0-9]{1,6}) minutes$/, (m) => `逾時 (${m[1]} 分)`],
  [/^the core daemon restarted(?: during this turn)?$/, () => "core daemon 重新啟動"],
  [/^lost the agent process$/, () => "agent 的程序不見了"],
  [/^the agent finished$/, () => "agent 結束但沒有完成任務"],
  [/^the agent reported an error(?:: (.+))?$/s, (m) => `agent 回報錯誤${m[1] ? `：${m[1]}` : ""}`],
  [/^the agent exited \((.+?)\)(?:: (.+))?$/s, (m) => `agent 異常結束 (${m[1]})${m[2] ? `：${m[2]}` : ""}`],
  [/^stopped by the user$/, () => "已由你停止"],
  [/^stopped by the coordinator chat$/, () => "已由主對話停止"],
  // 0.6.1 以前的對話留下的紀錄 (之後的版本不再停止回合)
  [/^the chat reached its ([0-9]+) MiB limit, so the rest of the output is not recorded; the turn was stopped$/, (m) => `對話到達 ${m[1]} MiB 上限，之後的輸出不記錄，回合已停止`],
  [/^stopped$/, () => "Auto 已停止"],
  [/^the task no longer exists$/, () => "任務已不存在"],
  [/^the task was cancelled$/, () => "任務已取消"],
  [/^the task was started again$/, () => "任務已重新開始"],
  [/^task ([0-9]+) was cancelled$/, (m) => `任務 #${m[1]} 已取消`],
  [new RegExp(`^the task is no longer claimed by ${AGENT}$`), (m) => `任務已不由 ${m[1]} 處理`],
  [/^could not record the start$/, () => "無法記錄開始"],
  [/^could not start the agent: (.+)$/s, (m) => `無法啟動 agent：${m[1]}`],
];

/** core 的停止原因 → 中文 (結尾的 ` without completing the task` 為「，未完成任務」)；不認得的照原文 */
export function reasonText(reason: string): string {
  const tail = " without completing the task";
  const cut = reason.endsWith(tail);
  const body = (cut ? reason.slice(0, -tail.length) : reason).replace(/^(?:auto|task): /, "");
  for (const [re, f] of REASON) {
    const m = re.exec(body);
    if (m) return cut ? `${f(m)}，未完成任務` : f(m);
  }
  return reason;
}

/** 任務的結果或失敗原因：第一行翻譯，其他照原文 */
export function resultText(result: string): string {
  const [first = "", ...rest] = result.split("\n");
  return [reasonText(first), ...rest].join("\n");
}

// ---------------------------------------------------------------- 通知 (待辦頁)

const SCHEDULE_NOTICE: [RegExp, (m: RegExpExecArray) => string][] = [
  [/^schedule [0-9]+ "(.*)": the pipeline of (\S+) failed ([0-9]+) times in a row, so it no longer wakes the chat$/s, (m) => `「${m[1]}」：${m[2]} 的 pipeline 連續失敗 ${m[3]} 次，先不再喚醒。到對話回覆後重新計算`],
  [/^schedule [0-9]+ "(.*)" was paused: (.+)$/s, (m) => `排程「${m[1]}」已暫停：${scheduleNote(m[2]!)}`],
  [/^schedule [0-9]+ "(.*)" was paused after ([0-9]+) failures in a row: (.+)$/s, (m) => `排程「${m[1]}」連續失敗 ${m[2]} 次，已暫停：${scheduleNote(m[3]!)}`],
  [new RegExp(`^${AGENT} (proposed|added) watch [0-9]+: (.+)$`, "s"), (m) => `${m[1]} ${m[2] === "added" ? "開始盯 MR" : "想盯 MR"} (${m[3]})${m[2] === "added" ? "" : "：到「排程」頁啟用"}`],
  [new RegExp(`^${AGENT} (proposed|added) schedule [0-9]+ "(.*)" \\((.+)\\)$`, "s"), (m) => `${m[1]} ${m[2] === "added" ? "新增了排程" : "想新增排程"}「${m[3]}」(${m[4]})${m[2] === "added" ? "" : "：到「排程」頁啟用"}`],
];
const FLOW_NOTICE: [RegExp, (m: RegExpExecArray) => string][] = [
  [/^flow run [0-9]+ "(.*)" waits for you at step "(.*)"$/s, (m) => `流程「${m[1]}」等你確認：${m[2]}`],
  [/^flow run [0-9]+ "(.*)" stopped at step "(.*)": it reached its limit$/s, (m) => `流程「${m[1]}」停在「${m[2]}」：到次數上限`],
  [/^flow run [0-9]+ "(.*)" failed at step "(.*)"$/s, (m) => `流程「${m[1]}」在「${m[2]}」失敗`],
  [/^flow run [0-9]+ "(.*)" is stuck: no step can start$/s, (m) => `流程「${m[1]}」停住了：沒有步驟能開始`],
  [/^flow run [0-9]+ "(.*)" finished$/s, (m) => `流程「${m[1]}」完成`],
];
const FLOW_EDIT_NOTICE: [RegExp, (m: RegExpExecArray) => string][] = [
  [new RegExp(`^${AGENT} changed (?:the flow|run ([0-9]+) of the flow) ("(?:[^"\\\\]|\\\\.)*"): (.+)$`, "s"), (m) => `${m[1]} 改了${m[2] === undefined ? "" : "執行中的"}流程「${m[3]!.replace(/^"([^\\]*)"$/s, "$1")}」：${changeList(m[4]!)}`],
];
const WAKE_NOTICE: [RegExp, (m: RegExpExecArray) => string][] = [
  [/^(?:(.+?): )?the wake "(.*)" could not start and was dropped: (.+)$/s, (m) => `${m[1] ? `${m[1]}：` : ""}喚醒「${m[2]}」無法開始，已取消：${errorText(m[3]!) ?? m[3]}`],
];
const HELD_NOTICE: [RegExp, (m: RegExpExecArray) => string][] = [
  [new RegExp(`^${AGENT}: a turn is waiting and starts by itself: (.+)$`, "s"), (m) => `${m[1]} 的回合在等容器，可以用時自動開始：${errorText(m[2]!) ?? m[2]}`],
];
const BACKGROUND_NOTICE: [RegExp, (m: RegExpExecArray) => string][] = [
  [
    /^(?:([a-z][a-z0-9_-]*): )?background work left by the turn was stopped after ([0-9]+) idle minutes \(web\.background_minutes\); use uran-bg to keep a process running(?:: (.+))?$/s,
    (m) => `${m[1] ? `${m[1]}：` : ""}回合結束後，背景工作閒置 ${m[2]} 分鐘，已停止${m[3] ? `：${m[3]}` : ""}。要繼續執行的程式請用 uran-bg 啟動`,
  ],
];
/** 主對話不能代核准的原因 (`threads.rs` 的 `approve`) */
const refusedText = (why: string): string =>
  why.startsWith("only a chat running on Opus") ? "主對話的模型不是 Opus 或 Fable" : why.startsWith("it expires before") ? "生效前就會逾時" : /is not in agents\..+\.approves/.test(why) ? "不在「代你核准」的範圍，或內容無法完整顯示" : why;
const PARENT_NOTICE: [RegExp, (m: RegExpExecArray) => string][] = [
  [new RegExp(`^${AGENT} stopped thread "(.*)"$`, "s"), (m) => `主對話 ${m[1]} 停止了 Thread「${m[2]}」`],
  [new RegExp(`^${AGENT} approved approval ([0-9]+) \\((.+?)\\): (.*?)(?: — (?:runs in [0-9]+ s unless you cancel|takes effect now))?$`, "s"), (m) => `主對話 ${m[1]} 核准 #${m[2]} (${actionLabel(m[3]!)})：${m[4]}`],
  [new RegExp(`^${AGENT} denied approval ([0-9]+) \\((.+?)\\)$`), (m) => `主對話 ${m[1]} 拒絕 #${m[2]} (${actionLabel(m[3]!)})`],
  [new RegExp(`^${AGENT} (approved|denied) the permission prompt for (\\S+) of thread "(.*?)"(?:: (.*?)(?: — (?:runs in ([0-9]+) s unless you deny it in that thread|takes effect now))?)?$`, "s"), (m) => `主對話 ${m[1]} ${m[2] === "denied" ? "拒絕" : "允許"} Thread「${m[4]}」執行 ${m[3]}${m[5] ? `：${m[5]}` : ""}${m[6] ? ` (${m[6]} 秒後生效，可在 Thread 拒絕)` : ""}`],
  [new RegExp(`^${AGENT} could not approve approval ([0-9]+) \\((.+?)\\): (.+)$`, "s"), (m) => `主對話 ${m[1]} 不能核准 #${m[2]} (${actionLabel(m[3]!)})，請自行決定：${refusedText(m[4]!)}`],
  [new RegExp(`^${AGENT} could not approve the permission prompt for (\\S+) of thread "(.*)": (.+)$`, "s"), (m) => `主對話 ${m[1]} 不能允許 Thread「${m[3]}」執行 ${m[2]}，請自行決定：${refusedText(m[4]!)}`],
  [/^approval ([0-9]+) \((.+?)\) was not approved automatically and waits for your decision$/, (m) => `#${m[1]} (${actionLabel(m[2]!)}) 沒有自動核准，請自行決定`],
  [/^the permission prompt for (\S+) was not approved automatically and waits for your decision$/, (m) => `${m[1]} 的權限詢問沒有自動核准，請自行決定`],
];
const DISPATCH_NOTICE: [RegExp, (m: RegExpExecArray) => string][] = [
  [
    new RegExp(`^${AGENT}: its task turns keep failing right away, so ([0-9]+) dispatched task\\(s\\) wait until (.+) \\(see the last failed task for the reason\\); after fixing it, start one of them yourself: when its turn succeeds, the queue continues$`),
    (m) => `${m[1]} 的任務一開始就失敗，佇列中的 ${m[2]} 個任務等到 ${m[3]} 再開始 (原因見最近失敗的任務)；修好後自己開始其中一個，成功後佇列就繼續`,
  ],
  [
    new RegExp(`^${AGENT}: gave up starting ([0-9]+) dispatched task\\(s\\) \\((.+?)\\) after about 30 minutes: (.*); they stay in the Task List, start them again when it is fixed$`, "s"),
    (m) => `${m[1]} 的 ${m[2]} 個任務 (${m[3]!.replace(/[0-9]+/g, "#$&")}) 約 30 分鐘開始不了，已移出佇列：${errorText(m[4]!) ?? m[4]}。任務還在清單，修好後再開始`,
  ],
];
const NOTICE_SETTING: Record<string, string> = { model: "模型", subagent_model: "Subagent 模型", parallel: "並行數", compact_tokens: "自動壓縮的大小", context_1m: "1M context", read_gate: "大檔分段讀" };
/** `tuned` 的通知改的是哪個設定；值由 Agent 選，不含在內 */
export const tunedSetting = (text: string): string => NOTICE_SETTING[/ changed its own (\w+): /.exec(text)?.[1] ?? ""] ?? "設定";
/** 設定值 (JSON)：null 為預設，字串不加引號 */
const settingValue = (v: string) => (v === "null" ? "預設" : v.replace(/^"(.*)"$/s, "$1"));
const REVIEW_NOTICE: [RegExp, (m: RegExpExecArray) => string][] = [[/^the Claude settings of environment (\S+) are ready for review$/, (m) => `環境 ${m[1]} 的 Claude 設定改好了，等你檢視`]];
const TUNED_NOTICE: [RegExp, (m: RegExpExecArray) => string][] = [
  [new RegExp(`^${AGENT} changed its own (\\w+): (.+) → (.+)$`, "s"), (m) => `Agent ${m[1]} 改了自己的${NOTICE_SETTING[m[2]!] ?? ` ${m[2]} `}：${settingValue(m[3]!)} → ${settingValue(m[4]!)}`],
];
/** 種類 (core 的 `notices.kind`) → 它的規則：通知含 Agent 寫的標題與內容，不可套用到別種的規則而看起來像另一件事 */
const SCAN_NOTICE: [RegExp, (m: RegExpExecArray) => string][] = [
  [new RegExp(`^${AGENT}: scan (found|removed) (\\S+): (.*)$`, "s"), (m) => resultNotice(m[1]!, m[2] === "removed", m[3]!, toolLabel(m[3]!) ?? m[3]!, m[4]!) ?? m[0]],
  [new RegExp(`^${AGENT}: scan held (.*)$`, "s"), (m) => `${m[1]} ${heldText(m[2]!)}，之後對外的動作要你核准，到對話按「解除」為止`],
  [new RegExp(`^${AGENT}: scan (blocked|noticed) (\\S+): (.*)$`, "s"), (m) => scanNotice(m[1]!, m[2]!, m[3]!, toolLabel(m[3]!) ?? m[3]!, m[4]!) ?? m[0]],
];
const LOBBY_NOTICE: [RegExp, (m: RegExpExecArray) => string][] = [[/^lobby topic [0-9]+: the agents used all of their mentions and wait for you to continue$/, () => "大廳的 Agent 接力次數用完了，等你按「繼續」"]];

const PEERS_NOTICE: [RegExp, (m: RegExpExecArray) => string][] = [[/^threads on two hosts sent each other ([0-9]+) messages in chat "(.*)"$/s, (m) => `「${m[2]}」的 Thread 跨主機連續互傳了 ${m[1]} 則，仍在繼續`]];
const SERVER_NOTICE: [RegExp, (m: RegExpExecArray) => string][] = [[/^(\S+) shares port ([0-9]+) with (\S+)$/, (m) => `${m[1]} 分享 port ${m[2]} 給 ${m[3]}`]];

const BACKUP_NOTICE: [RegExp, (m: RegExpExecArray) => string][] = [
  [/^no backup for an hour: (.+)$/s, (m) => `已經一小時沒有備份成功：${m[1]}`],
  [/^the PostgreSQL backup failed: the database is (.+) \(over 2 GiB\).*$/s, (m) => `PostgreSQL 有 ${m[1]}，超過 2 GiB，不會自動備份。請以 uran db forward 連上後自行 pg_dump`],
  [/^some databases are not backed up: (.+)$/s, (m) => `有 database 沒有備份到：${m[1]}`],
  [/^the PostgreSQL backup failed: (.+)$/s, (m) => `PostgreSQL 備份失敗：${m[1]}`],
];

const NOTICE = new Map([
  ["backup_failed", BACKUP_NOTICE],
  ["tool_scan", SCAN_NOTICE],
  ["lobby", LOBBY_NOTICE],
  ["peers", PEERS_NOTICE],
  ["server", SERVER_NOTICE],
  ["schedule", SCHEDULE_NOTICE],
  ["flow", FLOW_NOTICE],
  ["flow_edit", FLOW_EDIT_NOTICE],
  ["wake", WAKE_NOTICE],
  ["held", HELD_NOTICE],
  ["background", BACKGROUND_NOTICE],
  ["parent", PARENT_NOTICE],
  ["dispatch", DISPATCH_NOTICE],
  ["dispatch_dropped", DISPATCH_NOTICE],
  ["claude_review", REVIEW_NOTICE],
  ["tuned", TUNED_NOTICE],
]);
/** 對話中的通知沒有種類：由 uran 開頭的先比對，可以有標題在前的喚醒最後 */
const CHAT_NOTICE = [...PARENT_NOTICE, ...DISPATCH_NOTICE, ...SCHEDULE_NOTICE, ...BACKGROUND_NOTICE, ...SCAN_NOTICE, ...WAKE_NOTICE];

/** core 的通知 → 中文；不認得的照原文。待辦頁的通知帶 `kind` */
export function noticeText(text: string, kind?: string): string {
  for (const [re, f] of kind === undefined ? CHAT_NOTICE : (NOTICE.get(kind) ?? [])) {
    const m = re.exec(text);
    if (m) return f(m);
  }
  return text;
}

// ---------------------------------------------------------------- 排程

const NOTE: [RegExp, (m: RegExpExecArray) => string][] = [
  [/^([0-9]+) minutes late$/, (m) => `晚了 ${m[1]} 分鐘`],
  [/^a run was skipped because the previous one was still going$/, () => "上一次還在執行，略過了一次"],
  [/^a run was skipped because the previous one still waits for an approval$/, () => "上一次還在等核准，略過了一次"],
  [/^the turn failed; open the chat to see why$/, () => "回合失敗：打開對話看原因"],
  [/^its agent does not exist$/, () => "Agent 不存在：換一個 Agent 再啟用"],
  [/^its agent was deleted$/, () => "Agent 已刪除：換一個 Agent 再啟用"],
  [/^its cron expression is not valid$/, () => "cron 不正確：修改後再啟用"],
  [/^all its merge requests are merged or closed$/, () => "盯的 MR 都合併或關閉了"],
  [/^reached web\.watch_wakes_per_day; the changes are sent when the limit allows$/, () => "已達每日喚醒上限，有空位時一起送出"],
];

/** 排程上一次沒有執行或失敗的原因 → 中文；不認得的照原文 */
export function scheduleNote(text: string): string {
  for (const [re, f] of NOTE) {
    const m = re.exec(text);
    if (m) return f(m);
  }
  return errorText(text) ?? text;
}

// ---------------------------------------------------------------- 操作失敗的訊息

const CHECK_FIRST = "先確認 GitLab 上的內容，再決定要不要重試";

/** 送出後結果不明 (GitLab 或中間的服務沒有正常回應)：操作可能已生效，要重讀才知道 */
export const maybeApplied = (message: string): boolean => /\bmay (?:already )?have been applied\b|^(?:oberon: )?oberon (?:did not answer in time|disconnected)|^uran core did not answer in time$|\bso the result is unknown\b/.test(message);

/** 「已有進行中的任務」的訊息中的任務 id (不是這種訊息時為 null) */
export function openTaskOf(message: string): number | null {
  const id = /\btask ([1-9][0-9]{0,15}) is already open for (?:this|the same) /.exec(message)?.[1];
  return id === undefined ? null : Number(id);
}

const CONFIRM_STATE: Record<string, string> = { open: "未回答", sending: "送出中", later: "之後再說", agreed: "已同意", changed: "已改", withdrawn: "已撤回" };

/** 加入的主機的錯誤 (host_link.rs、titania 的 control.rs)：開頭是主機名稱，以整句比對 */
const HOST_ERROR: [RegExp, (m: RegExpExecArray) => string][] = [
  [/^the secrets and keys of ([a-z][a-z0-9-]*) cannot be changed from here unless .*$/, (m) => `${m[1]} 的 Secret 與金鑰不能從這裡改。它的設定跟著 ${HERE} 時才可以換值；新增與移除改 ${HERE} 的`],
  [/^\S+ changes the secrets or keys of this computer; do it there \(its own WebUI, or uran in its terminal\)$/, () => "Secret 與金鑰只能在它所在的主機改"],
  [/^(\S+) has another address on this computer; its settings are not up to date yet$/, (m) => `${m[1]} 的網址和 manager 的不同，設定還沒跟上，沒有寫入憑證`],
  [/^the secrets of this uran are locked: the login keychain .*$/, () => "Secret 鎖著，沒有寫入。解開登入鑰匙圈，或在終端機執行 uran encrypt unlock"],
  [/^the secrets of this uran are locked.*$/, () => "Secret 鎖著，沒有寫入。manager 連上後會自動解鎖；沒有解開時，在鎖著的主機執行 uran encrypt unlock 並輸入復原碼"],
  [/^the settings of ([a-z][a-z0-9-]*) cannot be changed from here; .*$/, (m) => `${m[1]} 的設定不能從這裡改。跟著 ${HERE} 的，改 ${HERE} 的就會跟著改`],
  [/^the settings here follow another computer; change them there$/, () => "設定跟著另一台電腦，請到被跟著的電腦改"],
  [/^the settings here follow ([a-z][a-z0-9-]*); change them there$/, (m) => `設定跟著 ${m[1]}，請到 ${m[1]} 改`],
  [/^this is no longer allowed only here$/, () => "這一項已經不是另外允許的，請重新整理"],
  // 設定跟著時的進度 (host_follow.rs)
  [/^the settings here need a confirmed migration first \(uran config migrate --yes\)$/, () => "設定要先確認遷移：在終端機執行 uran config migrate --yes"],
  [/^the settings here follow another computer, so they are not passed on$/, () => "manager 的設定也跟著別的電腦，所以不再往下傳"],
  [/^the settings changed while they were sent; trying again$|^the settings did not arrive whole; trying again$/, () => "設定沒有完整送到，會自動再送"],
  [/^saved, but restarting egress or portia failed \(details in `uran logs daemon` there\)$/, () => "設定已存檔，但白名單的服務沒有重啟成功：在同一台主機執行 uran logs daemon 看原因"],
  [/^cannot rename (\S+) to (\S+) yet: (.+)$/s, (m) => `還不能把 ${m[1]} 改名成 ${m[2]}：${errorText(m[3]!) ?? m[3]}`],
  [/^installing the components of (\S+)$/, (m) => `正在安裝 ${m[1]} 的環境元件`],
  [/^components of ([a-z][a-z0-9-]*): (.+)$/s, (m) => `${m[1]} 的環境元件沒有裝好：${errorText(m[2]!) ?? m[2]}`],
  [/^([a-z][a-z0-9-]*) is not one of the hosts$/, (m) => `沒有加入 ${m[1]}，可能已經移除`],
  [/^([a-z][a-z0-9-]*): the connection was lost; try again$/, (m) => `${m[1]} 斷線了，請再試一次`],
  [/^([a-z][a-z0-9-]*): connecting$/, (m) => `還在連 ${m[1]}，請稍候`],
  [/^([a-z][a-z0-9-]*): different version: uran (\S+) there, (\S+) here; .*$/, (m) => `${m[1]} 的 uran 是 ${m[2]}，manager 是 ${m[3]}：更新到同一版才能連`],
  [/^the connection to ([a-z][a-z0-9-]*) was lost before it answered, so the result is unknown; .*$/, (m) => `${m[1]} 斷線了，操作可能已完成：到 ${m[1]} 確認後再試`],
  [/^([a-z][a-z0-9-]*) did not answer in time, so the result is unknown; .*$/, (m) => `${m[1]} 沒有及時回應，操作可能已完成：到 ${m[1]} 確認後再試`],
  [/^uran restarted there during this operation, so its result is unknown; .*$/, () => "uran 剛好重啟，不知道有沒有完成：先確認再試"],
  [/^this operation is still running there; .*$/, () => "還在處理，請稍後再試"],
  [/^([a-z][a-z0-9-]*): cannot connect: (.+)$/s, (m) => `連不上 ${m[1]}：${errorText(m[2]!) ?? m[2]}`],
  [/^that computer has this key in ~\/\.ssh\/authorized_keys without command=; .*$/, () => "對方的 ~/.ssh/authorized_keys 裡，uran 的 key 少了 command=。到對方的終端機刪掉那一行，再執行 uran host allow，並照它印出的步驟做"],
  [/^(?!oberon )([a-z][a-z0-9-]*) did not answer in time$/, (m) => `${m[1]} 沒有及時回應，請再試一次`],
  [/^([a-z][a-z0-9-]*) is busy; try again$/, (m) => `${m[1]} 忙碌中，請再試一次`],
  [/^too many requests to ([a-z][a-z0-9-]*); try again in a minute$/, () => "請求太頻繁，請稍後再試"],
];

const ERROR: [RegExp, (m: RegExpExecArray) => string][] = [
  // 背景工作 (chat_jobs.rs)
  [/^the background job has already ended$/, () => "已經結束了"],
  [/^could not stop the background job$/, () => "停不了，請再試一次"],
  [/^cannot read the background jobs$/, () => "讀不到背景工作"],
  [/^cannot read the output of the background job$/, () => "讀不到輸出"],
  [
    /^the environment is waiting to be rebuilt: (?:.*? has unexpected mounts or managed settings \((.+)\); [0-9]+ session\(s\) are open.*|.*)$/s,
    (m) => `Environment 的容器要重建，正等執行中的 session 結束${m[1] ? `。原因：${m[1]}` : ""}`,
  ],
  [/^the environment is not ready: (.+)$/s, (m) => `Environment 的容器起不來：${m[1]}`],
  // 套用設定與重啟 (restart.rs)
  [/^uran is about to restart to apply settings, so no new turn can start; .*$/, () => "正在等待重啟來套用設定，不能開始新的回合：重啟後再試，或在系統頁取消重啟"],
  [/^uran is restarting to apply settings; try again in a minute$/, () => "正在重啟來套用設定，請稍後再試"],
  [/^no settings are waiting for a restart$/, () => "沒有待套用的設定 (可能已經套用)"],
  [/^a restart is already running$/, () => "重啟已在進行中"],
  [/^the restart has already started and cannot be canceled$/, () => "重啟已開始，不能取消"],
  // 更新 Claude Code (update.rs)
  [/^Claude Code is already being updated$/, () => "已經在更新 Claude Code"],
  [/^a restart is waiting or running; update Claude Code after it$/, () => "正在等待或進行重啟，重啟後再更新"],
  [/^uran was updated; run `uran start` in a terminal first$/, () => "uran 已換成新版，先在終端機執行 uran start"],
  [/^the settings need a full image rebuild; run `uran start` first$/, () => "有設定要重建整個 image 才生效，先在系統頁按「套用」，或在終端機執行 uran start"],
  [/^no restart is waiting$/, () => "沒有等待中的重啟 (可能已完成或取消)"],
  [/^`uran start` failed \(.*\); see the daemon log$/, () => "uran start 執行失敗"],
  [/^the uran executable was moved or removed; run `uran start` in a terminal$/, () => "uran 的執行檔已移走或刪除，請在終端機執行 uran start"],
  [/^`uran update claude` failed \(.*\); see the daemon log$/, () => "uran update claude 執行失敗"],
  [/^`uran update claude` ended without a result; see the daemon log$/, () => "uran update claude 中途結束，沒有回報結果"],
  [/^`uran start` ended without a result; see the daemon log$/, () => "uran start 中途結束，沒有回報結果"],
  [/^at most ([0-9]+) minutes$/, (m) => `最多 ${m[1]} 分鐘`],
  [/^at most ([0-9]+) forwards at a time$/, (m) => `同時最多 ${m[1]} 個轉送`],
  [
    /^environment (\S+) already has ([0-9]+) permanent forwards, the maximum \(([0-9, ]+)\); the user has to stop one first( \(not approved: approval [0-9]+ is still pending\))?$/,
    (m) => `Environment ${m[1]} 的永久轉送已滿 ${m[2]} 個 (${m[3]})：先到「設定 → 管理環境」停止一個${m[4] ? "，再核准一次" : ""}`,
  ],
  [
    /^port ([0-9]+) is used by the permanent forward of the database \(db\.forward\)( \(not approved: approval [0-9]+ is still pending\))?$/,
    (m) => `主機的 port ${m[1]} 由資料庫的永久轉送使用${m[2] ? "：先到「設定 → 資料庫」停止，再核准一次" : ""}`,
  ],
  [/^port ([0-9]+) is uran's WebUI port and cannot be forwarded$/, (m) => `主機的 port ${m[1]} 由 uran 的 WebUI 使用，不能轉送`],
  [/^port ([0-9]+) is in use on this computer$/, (m) => `${HERE} 的 port ${m[1]} 已被占用`],
  [/^port ([0-9]+) and the next ([0-9]+) are in use on this computer$/, (m) => `${HERE} 的 port ${m[1]} 和之後的 ${m[2]} 個都被占用，請自己選一個`],
  [/^port ([0-9]+) is used by the uran on this computer$/, (m) => `port ${m[1]} 是 ${HERE} 的 uran 要用的，請換一個`],
  [/^(\S+\.localhost) is already used by port ([0-9]+) of environment (\S+); pick another name( \(not approved: approval [0-9]+ is still pending\))?$/, (m) => `${m[1]} 已由 ${m[3]} 的 port ${m[2]} 使用，${m[4] ? "先停止那個轉送，再核准一次" : "請換一個名稱"}`],
  [/^(\S+\.localhost) is used by the WebUI \(web\.hostname\); pick another name$/, (m) => `${m[1]} 由 WebUI 使用，請換一個名稱`],
  [/^at most ([0-9]+) HTTPS names$/, (m) => `最多 ${m[1]} 個 HTTPS 名稱，先停止一個`],
  [/^port ([0-9]+) (is the WebUI's \(web\.port\)|is already forwarded), but HTTPS forwards need it; change web\.dev_port$/, (m) => `HTTPS 要用的 port ${m[1]} 已由${m[2]!.includes("WebUI") ? " WebUI " : "其他轉送"}使用：到「設定 → WebUI」換 HTTPS 轉送的 port`],
  [/^cannot listen on 127\.0\.0\.1 and \[::1\] port ([0-9]+) \(.*\); free the port or change web\.dev_port$/, (m) => `主機的 port ${m[1]} 被其他程式占用：關掉它，或到「設定 → WebUI」換 HTTPS 轉送的 port`],
  [/^port ([0-9]+) is used by the HTTPS forwards \(web\.dev_port\)$/, (m) => `主機的 port ${m[1]} 由 HTTPS 轉送使用，請換一個`],
  [/^(\S+\.localhost) is not (?:forwarded|a permanent forward of \S+)$/, (m) => `${m[1]} 已經沒有轉送`],
  [/^port ([0-9]+) is already forwarded$/, (m) => `主機的 port ${m[1]} 已在轉送`],
  [/^(?:host )?ports below 1024 cannot be (?:forwarded to the host|used; give a host_port of 1024 or above)$/, () => "主機的 port 要 1024 以上"],
  [/^this browser cannot be taken over: the program driving it was not found$/, () => "不能接手：找不到操作這個瀏覽器的程式"],
  [/^the browser view (?:is not open|ended)$/, () => "瀏覽器畫面已結束，請重新打開"],
  [/^the browser view is turned off \(agent\.browser_view\)$/, () => "瀏覽器畫面已關閉，可在「設定 → Agent 共用設定」開啟"],
  [/^take over the browser first$/, () => "已經交還，操作沒有送出"],
  [/^[0-9]+ browser views are already open; close one first$/, () => "同時看的瀏覽器畫面太多，請先關閉一個"],
  [/^too many requests(?:; try again in a minute)?$/, () => "請求太頻繁，請稍後再試"],
  [/^too many pending changes \(at most ([0-9]+)\); confirm or cancel some first$/, (m) => `等你在終端機確認的設定變更太多 (最多 ${m[1]} 個)，請先確認或取消`],
  [/^([0-9]+) session\(s\) are running and may be using the cache; try again when they finish$/, (m) => `有 ${m[1]} 個 session 可能正在用，結束後才能清`],
  [/^another uran is starting services( \(pid [0-9]+\))?$/, () => "uran 正在啟動或建置，完成後才能清"],
  [/^a program is using the package cache$/, () => "有程式正在用套件快取，結束後才能清"],
  [/^no agent container is running$/, () => "沒有執行中的 Agent 容器"],
  [/^uran does not use a Podman machine$/, () => "uran 沒有使用 Podman 的虛擬機"],
  [/^fstrim did not trim any disk$/, () => "虛擬機的硬碟不支援 fstrim"],
  [/^another installation is running for this environment; wait for it to finish$/, () => "這個環境正在安裝，等完成後再試"],
  [/^the components of this environment changed; reload and try again$/, () => "清單已在別處改變，重新整理後再試"],
  [/^(\S+): the official image was built ([0-9]+) day\(s\) ago; uran waits ([0-9]+) days .*$/, (m) => `${m[1]} 的官方 image 在 ${m[2]} 天前建立，未滿 ${m[3]} 天：過幾天再試，或勾選放行`],
  [/^(\S+): cannot pull .*$/, (m) => `${m[1]} 拉取失敗：沒有這個版本，或連不上 registry`],
  [/^cannot read the versions from the registry$/, () => "讀不到版本清單：確認能連上 registry，或直接輸入版本"],
  [/^too many (?:items|packages|forwards|agents)$/, () => "數量超過上限"],
  // titania 的固定訊息 (moons/titania/src/api.rs)；連線中斷與逾時時操作可能已經送到 core
  // 送到 GitLab 的文字 (web_review.rs 的 check_keys)
  [/^the (body|title|description|branch|reply) contains a uran secret; remove it first$/, (m) => `${({ body: "留言", title: "標題", description: "描述", branch: "分支名稱", reply: "回覆" } as Record<string, string>)[m[1]!]}含 uran 設定的秘密，沒有送出：先移除 (不能以確認略過)`],
  [/^a configured secret cannot be checked, so text that looks like a key is not sent; .*$/, () => "內容有像金鑰的字串，但有設定的秘密讀不到，無法確認不是它，沒有送出：先以 uran secret set 修好"],
  [/^the text looks like it contains a key; confirm to send it anyway$/, () => "內容有像金鑰的字串，沒有送出"],
  [/^uran core is not connected$/, () => "沒有連上 uran core：稍後重新整理，確認操作是否完成後再試"],
  [/^uran core did not answer in time$/, () => "uran core 沒有及時回應，操作可能已完成：重新整理確認後再試"],
  [/^unexpected reply from uran core; if uran was just updated, run uran start$/, () => "uran core 的回應不符預期；剛更新 uran 時請先執行 uran start"],
  [/^the result is too large$/, () => "結果太大，無法顯示"],
  [/^request body is too large$/, () => "內容太大，沒有送出"],
  [/^request body timed out$/, () => "內容傳送逾時，請再試一次"],
  [/^(?:not ready|unavailable)$/, () => "WebUI 還沒準備好，稍後再試"],
  [/^(?:login required|invalid CSRF token)$/, () => "登入已到期，剛才的操作沒有完成"],
  // oberon 的固定訊息：GitLab 上的內容在讀取之後改過
  [/^changed on GitLab since it was opened; reload$/, () => "GitLab 上已有更新 (例如新的留言)，沒有儲存；已重新讀取，確認後再儲存"],
  [/^new commits were pushed; reload(?: \(.*\))?$/, () => "已有新的 commit，沒有送出；已重新讀取，確認後再操作"],
  // GitLab 的 job 清單與重新執行要 Pipeline 權限 (docs/gitlab/README.md)
  [/^GET \/projects\/[0-9]+\/pipelines\/[0-9]+\/jobs(?:\?\S*)?: HTTP 403$/, () => "讀不到 job (HTTP 403)：確認 bot token 有 Pipeline 讀取權限，且 bot 在這個專案看得到 CI"],
  [/^POST \/projects\/[0-9]+\/pipelines\/[0-9]+\/retry: HTTP 403$/, () => "不能重新執行 (HTTP 403)：確認 bot token 有 Pipeline 更新權限，且 bot 在這個專案能執行 CI"],
  [/^(?:POST|PUT|DELETE) \S+: (?:.*\b)?HTTP ([0-9]{3}) \((?:.*, not retried: |after a retry: )?may have been applied\)$/, (m) => `GitLab 回應 HTTP ${m[1]}，但操作可能已生效：${CHECK_FIRST}`],
  [/^(?:POST|PUT|DELETE) .*\(may have been applied\)$/, () => `GitLab 的回應中斷，但操作可能已生效：${CHECK_FIRST}`],
  [/^oberon (?:did not answer in time|disconnected)$/, () => `GitLab connector 沒有及時回應；剛才若是送出操作，可能已生效：${CHECK_FIRST}`],
  [/^task ([0-9]+) is already open for (?:this|the same) (merge request|issue)$/, (m) => `這個 ${m[2] === "issue" ? "Issue" : "MR"} 已有進行中的任務 #${m[1]}，沒有另外建立`],
  [/^branch (\S+) already exists$/, (m) => `分支 ${m[1]} 已存在：換一個分支名稱`],
  [/^branch (\S+) was created, but the merge request was not: (.+?)(?:; create it on GitLab or use another branch name)?$/, (m) => `分支 ${m[1]} 已建立，但 MR 沒有建立 (${errorText(m[2]!) ?? m[2]})：在 GitLab 由這個分支開 MR，或換一個分支名稱再建立`],
  [/^task ([0-9]+) is untrusted: confirm that you want to start it$/, (m) => `任務 #${m[1]} 不受信任：重新開啟對話框，確認來源後再開始`],
  [new RegExp(`^${AGENT} has the task queue off; turn it on first \\(.*\\)$`), (m) => `${m[1]} 沒有開任務佇列：先在「設定 → 工作模式」開啟`],
  // 立即開始與對話 (web_chats.rs、chats.rs、chat.rs、task_run.rs、web.rs)
  [/^task ([0-9]+) is not waiting in the queue$/, (m) => `任務 #${m[1]} 已不在佇列 (可能已由 Agent 接手、完成或取消)`],
  [/^task ([0-9]+) is held \(waiting for the user's (answer|approval)(?:: uran task questions)?\)$/, (m) => `任務 #${m[1]} 保留中：等你${m[2] === "answer" ? "回答提問" : "核准"}`],
  [/^task ([0-9]+) is held \(checking the item on GitLab; it starts after the check\)$/, (m) => `任務 #${m[1]} 正在向 GitLab 確認，確認後才能開始`],
  [/^task ([0-9]+) cannot be started from the WebUI$/, (m) => `任務 #${m[1]} 不能在 WebUI 開始`],
  [new RegExp(`^task ([0-9]+) is assigned to ${AGENT}$`), (m) => `任務 #${m[1]} 已指派給 ${m[2]}`],
  [/^(?:the GitLab connector \(oberon\)|oberon \(GitLab connector\)) is not connected$/, () => "GitLab connector 沒有連線：稍後再試，或以 uran status 確認"],
  [new RegExp(`^${AGENT} is already running ([0-9]+) task\\(s\\) \\(agents\\.\\S+\\.parallel = ([0-9]+)\\); wait for one to finish$`), (m) => `${m[1]} 正在執行 ${m[2]} 個任務 (同時最多 ${m[3]} 個)：等其中一個結束再開始`],
  [/^(?:at most|there are already) ([0-9]+) open chats; (?:close|archive) some first$/, (m) => `開啟的對話已達上限 (${m[1]} 段)：先封存一些`],
  [new RegExp(`^chat \\S+ runs in Environment (\\S+), but ${AGENT} now uses (\\S+); start a new chat$`), (m) => `這段對話在 Environment ${m[1]}，但 ${m[2]} 已改用 ${m[3]}：請開一段新對話`],
  // 0.6.1 以前取消喚醒時留下的原因 (對話與通知的舊紀錄)
  [/^this chat has reached its size limit; start a new chat$/, () => "這段對話已達大小上限：請開一段新對話"],
  [/^the permission prompt was already answered or expired$/, () => "這個權限詢問已回答過或已過期"],
  [/^the message has already been sent or canceled$/, () => "這則訊息已送出或已取消"],
  [/^the agent is already receiving the message$/, () => "Agent 正在收這則訊息，不能取消"],
  [/^no turn is running to interrupt; the message is sent as soon as the agent can start$/, () => "沒有進行中的回合：可以開始時就會送出"],
  [/^replying to a message is turned off \(web\.reply\)$/, () => "「回覆訊息」已關閉"],
  [/^messages of a lobby chat cannot be replied to$/, () => "大廳的對話不能回覆某一則"],
  [/^the message you are replying to is no longer in this chat$/, () => "找不到要回覆的訊息，可能已刪除"],
  [/^only messages can be replied to$/, () => "只能回覆訊息"],
  [/^only your own messages can be sent now$/, () => "只能立即送出你自己的訊息"],
  // 附加的檔案 (uploads.rs)
  [/^an attached file is no longer there or belongs to another chat; attach it again$/, () => "附加的檔案已過期：再送一次會重新上傳"],
  [/^the upload is no longer there; attach the file again$|^the upload was interrupted; attach the file again$/, () => "上傳中斷了：請再送一次"],
  [/^the file is empty$/, () => "這是空的檔案"],
  [/^the file is larger than ([0-9]+) MiB$/, (m) => `檔案超過 ${m[1]} MB`],
  [/^(.+) is not accepted: agents may not read files with this name \(credentials or environment\)$/, (m) => `不收 ${m[1]}：Agent 不能讀這種檔名 (憑證或環境變數)`],
  [/^the upload area is full \(([0-9]+) of ([0-9]+) MiB, ([0-9]+) files\); .*$/, (m) => `上傳的檔案已滿 (${m[1]} / ${m[2]} MB，${m[3]} 個)：封存不需要的對話後再試`],
  [/^([a-z][a-z0-9-]*) is not set on this computer$/, (m) => `manager 沒有設定 ${m[1]}，先填入新值`],
  [/^the container engine did not list the containers in time$/, () => "容器引擎沒有及時回應"],
  [/^the core daemon is busy; try again$/, () => "core daemon 忙碌中，請再試一次"],
  // 送出前的審核 (comment_reviews.rs)
  [/^review ([0-9]+) is not waiting$/, () => "這一項已經處理過了"],
  [/^review ([0-9]+) changed meanwhile; check it again$/, () => "有一項剛才改過，再看一次再送"],
  [/^the comment contains a uran secret or hidden characters$/, () => "內容含 uran 的秘密或看不到的字元，移除後再儲存"],
  [/^line ([0-9]+) looks like a key \((.+)\); remove it first$/, (m) => `第 ${m[1]} 行像金鑰 (${m[2]})，移除後再儲存`],
  [/^(.+); it may already be on GitLab, so check there before sending again$/, (m) => `不確定有沒有送出 (${errorText(m[1]!) ?? m[1]})。先到 GitLab 看，再決定要不要重送`],
  [/^an earlier comment on this merge request was not sent; check it, then send this again$/, () => "前面有留言沒送出，先處理它再送"],
  [/^changing labels is off \(gitlab\.label_any is deny\)$/, () => "設定已改成不能改 label"],
  [/^commenting on (merge requests|issues) is off \(gitlab\.(?:mr|issue)\.comments is deny\)$/, (m) => `設定已改成不能在 ${m[1] === "issues" ? "Issue" : "MR"} 留言`],
  [/^(\S+) is not a trusted user or the bot$/, (m) => `${m[1]} 不在信任的使用者名單，不能加為 reviewer`],
  [/^commenting outside tasks is off \(gitlab\.comment_any is deny\)$/, () => "設定已改成不能在沒接手的 MR、Issue 留言"],
  // 待追認 (confirmations.rs)
  [/^lesson ([0-9]+) does not exist$/, () => "這則檢討已經移除了：重新整理"],
  [new RegExp(`^the lessons of ${AGENT} would exceed ([0-9]+) characters; the user must remove some first(?: \\(not approved: approval [0-9]+ is still pending\\))?$`), (m) => `沒有核准：${m[1]} 的自我檢討會超過 ${m[2]} 個字，先到 Agent 頁的 CLAUDE.md 移除幾則`],
  [/^confirmation ([0-9]+) does not exist$/, (m) => `待追認 #${m[1]} 已不存在：重新整理`],
  [/^confirmation ([0-9]+) is (open|sending|later|agreed|changed|withdrawn)$/, (m) => `待追認 #${m[1]} 剛才已變成「${CONFIRM_STATE[m[2]!]}」，沒有套用`],
  [/^confirmation ([0-9]+) changed meanwhile; try again$/, (m) => `待追認 #${m[1]} 剛才有變動，請再試一次`],
  [/^the original chat can still take the change; send it there \(without an agent\)$/, () => "原對話又可以送了，請直接送出"],
  [/^the chat is archived or its task has ended; confirm that both may be reopened$/, () => "這段對話剛才被封存，或任務已結束：再按一次送出，確認重新開啟"],
  [/^the original chat cannot take the change; choose an agent for a new chat$/, () => "原對話不能再送：再按一次送出，選 Agent 開新對話"],
  [/^the original chat cannot take the change, and an untrusted item cannot move to a new chat$/, () => "原對話不能再送，不受信任的也不能帶進新對話"],
  [/^the chat was (archived|deleted|stopped) before this was sent$/, (m) => `送出前對話已${m[1] === "archived" ? "封存" : m[1] === "deleted" ? "刪除" : "由你停止"}`],
  [/^you stopped the turn that carried this; the agent may not have applied it$/, () => "你停止了帶著這個修改的回合，Agent 可能還沒做"],
  [/^the core daemon restarted before this was sent$/, () => "送出前 core daemon 重新啟動"],
  [/^the turn that carried this failed; the agent may not have applied it$/, () => "帶著這個修改的回合失敗，Agent 可能還沒做"],
  [/^the previous answer of confirmation ([0-9]+) has a uran secret, shown as \[secret\]; replace that mark and send it again$/, (m) => `待追認 #${m[1]} 上次寫的內容含 uran 的秘密，顯示為 [secret]：換掉這個記號再送`],
  [/^you answered the same question in another item$/, () => "你在另一筆回答過相同的問題，Agent 照那個答案做"],
  [/^the approach changed; see the other item for this question$/, () => "Agent 換了作法，看同一個問題的另一筆"],
  // 流程 (commands/flows.rs、flows.rs)
  [/^this flow was changed or removed in the meantime; reload it$/, () => "流程剛才被改過或刪除了：重新整理再改"],
  [/^there are already ([0-9]+) flows; remove some first$/, (m) => `流程已達上限 (${m[1]} 個)：先刪除一些`],
  [/^there are already ([0-9]+) runs going; stop some first$/, (m) => `進行中的執行已達上限 (${m[1]} 次)：先停止一些`],
  [/^(flow|run) [0-9]+ does not exist$/, (m) => (m[1] === "flow" ? "流程已不存在" : "這次執行的紀錄已不存在")],
  [new RegExp(`^step "(.*)": agent ${AGENT} does not exist$`, "s"), (m) => `步驟「${m[1]}」的 Agent ${m[2]} 不存在：換一個`],
  [/^step "(.*)": host ([a-z][a-z0-9-]{0,31}) does not exist$/s, (m) => `步驟「${m[1]}」的主機 ${m[2]} 已經移除：換一個 Agent`],
  [/^host ([a-z][a-z0-9-]{0,31}) was removed or replaced$/, (m) => `主機 ${m[1]} 移除或換過了`],
  [new RegExp(`^that computer has no agent ${AGENT}, or does not let your flows use it; .*$`, "s"), (m) => `對方沒有 Agent ${m[1]}，或沒有允許你的流程使用`],
  [/^step "(.*)" is still going, so it cannot be removed or change hands between you and an agent$/s, (m) => `步驟「${m[1]}」還沒做完：不能刪除，也不能改由你或 Agent 來做`],
  [/^step "(.*)" already has a result, so its outcomes cannot change until it is over$/s, (m) => `步驟「${m[1]}」已經交出結果：做完之後才能改它的結果選項`],
  [/^this step is not waiting for you$/, () => "這一步已經不在等你確認"],
  [/^this step did not fail or reach its limit$/, () => "這一步已經沒有失敗，也沒有到次數上限"],
  [/^the step to go to is still going$/, () => "要跳到的步驟還在進行"],
  [/^this run is (already over|stopped; resume it first|not stopped|not stuck)$/, () => "這次執行的狀態已經改變"],
  [/^it ended without a result$/, () => "沒有交出結果就結束了"],
  [/^its turn failed; open the chat to see why$/, () => "回合失敗：開啟對話看原因"],
  [/^you stopped it$/, () => "你停止了它"],
  [/^its chat was (archived|deleted)$/, (m) => `對話已${m[1] === "archived" ? "封存" : "刪除"}`],
  [/^it handled an untrusted task, so its result is not used$/, () => "處理過不受信任的任務，結果不採用"],
  [/^the core daemon restarted twice during this step$/, () => "進行中 uran 重啟了兩次"],
  [/^this chat is archived$/, () => "對話已封存：先取消封存"],
  [/^a flow cannot be started from a thread; start it from the main chat$/, () => "Thread 裡不能開始流程：到主對話開始"],
  [/^a step of a flow cannot start a flow$/, () => "流程的步驟裡不能再開始流程"],
  [/^a lobby chat cannot start a flow$/, () => "大廳的對話不能開始流程：到流程頁開始"],
  [/^the flow was changed or removed after the request; ask again$/, () => "提出之後流程被改過或刪除了：請 Agent 重新提出"],
  [/^the chat that asked (no longer exists|handled an untrusted task)$/, (m) => (m[1] === "no longer exists" ? "提出的對話已不存在" : "提出的對話處理過不受信任的任務，不能開始流程")],
  // 大廳 (commands/lobby.rs、lobby.rs)
  [/^topic [0-9]+ does not exist$|^no such (?:message|chat) in this topic$/, () => "話題已不存在：重新整理"],
  [/^no mention is waiting to continue$/, () => "已經沒有等著繼續的訊息"],
  [/^the agents still have messages waiting; continue when they are done$/, () => "對方還有 5 則沒看完：等它做完再按「繼續」"],
  [/^agents may not mention each other \(lobby\.mentions is 0\)$/, () => "Agent 互相 @ 的次數是 0：先在「設定 → 一般」調高"],
  [/^the agent is already working on it$/, () => "Agent 已經在做了"],
  [/^the flow was changed after the request; ask again$/, () => "提出之後流程又改過：請 Agent 重新提出"],
  [/^the flow moved on, and now this change also needs the user's approval \((.*)\); read it again and ask again$/, (m) => `流程又往下走了，這時套用${loosenText(m[1]!)}：請 Agent 重新提出`],
  [/^version [0-9]+ of this flow does not exist$/, () => "這個版本已不在：重新整理"],
  [new RegExp(`^(?:approval [0-9]+ cannot be applied: )?(?:CLAUDE\\.md|the lessons) of ${AGENT} changed after the request; ask the agent to do it again(?:; it is now denied)?$`), (m) => `沒有寫入：提出之後 ${m[1]} 的 CLAUDE.md 或檢討又改過，請它重新整理`],
  // 排程 (schedules.rs、proto 的 schedules.rs)
  [/^must be 5 fields: minute hour day month weekday \(.*\)$/, () => "格式或範圍不對：分 0–59、時 0–23、日 1–31、月 1–12、星期 0–7"],
  [/^(?:schedule [0-9]+: )?(?:cron )?never matches a date$/, () => "這個 cron 永遠不會執行 (例如 2 月 30 日)"],
  [/^the host time zone cannot be read \(date \+%z\), so schedules cannot be timed$/, () => "讀不到主機的時區，無法排程"],
  [/^there are already ([0-9]+) schedules; remove some first$/, (m) => `排程已達上限 (${m[1]} 個)：先刪除一些`],
  [/^schedule ([0-9]+) does not exist$/, () => "排程已不存在 (可能已執行或刪除)：重新整理"],
  [/^schedule [0-9]+: a watch only starts when a merge request changes$/, () => "盯 MR 只在 MR 有變動時開始"],
  [/^this feature is off \((flows|schedules|lobby)\.enabled = false\); .*$/, (m) => `${m[1] === "flows" ? "流程" : m[1] === "lobby" ? "大廳" : "排程"}沒有開啟：到「設定 → 功能」開啟`],
  [/^schedule [0-9]+: enable it first$/, () => "先啟用再執行"],
  [/^schedule [0-9]+: it is (not|already) active$/, (m) => (m[1] === "not" ? "已經是暫停" : "已經是啟用中")],
  [/^schedule [0-9]+: its chat waits for an approval; the wake starts after it is decided$/, () => "這段對話還在等核准：決定後才會喚醒"],
  [new RegExp(`^schedule [0-9]+: agent ${AGENT} does not exist; edit it first$`), (m) => `Agent ${m[1]} 不存在：先修改排程，換一個 Agent`],
  [new RegExp(`^agent ${AGENT} does not exist$`), (m) => `Agent ${m[1]} 不存在`],
  [/^schedule [0-9]+ changed meanwhile; try again$/, () => "排程剛才有變動，請再試一次"],
  // 網路與套件白名單 (policy.rs)；套件前面有生態系
  [/^((?:(?:npm|nuget|pypi) )?\S+) is paused; resume it to allow it again \(`uran (?:network|package) resume .+`\)$/, (m) => `${m[1]} 已暫停：在清單按「恢復」`],
  [/^((?:(?:npm|nuget|pypi) )?\S+) is still allowed by (\S+); pause \S+ first$/, (m) => `${m[1]} 仍被 ${m[2]} 允許：先暫停 ${m[2]}`],
  [/^((?:(?:npm|nuget|pypi) )?\S+) is not in the allowlist$/, (m) => `${m[1]} 已不在白名單`],
  [/^(\S+) is required by Claude Code and cannot be (removed|paused)$/, (m) => `${m[1]} 是 Claude Code 必要的網域，不能${m[2] === "removed" ? "移除" : "暫停"}`],
  [/^((?:(?:npm|nuget|pypi) )?\S+) is already paused$/, (m) => `${m[1]} 已經是暫停`],
  [/^((?:(?:npm|nuget|pypi) )?\S+) is not paused$/, (m) => `${m[1]} 沒有暫停`],
  // GitHub、GitLab 的設定 (github.rs、config.rs)
  [/^app_id is required when enabled$/, () => "啟用前要先填 App ID"],
  [/^set github\.repos or github\.owners$/, () => "啟用前要先填「Repo」或「擁有者」"],
  [/^(repos|exclude) must be owner\/repo: (".*")$/, (m) => `「${m[1] === "repos" ? "Repo" : "排除的 repo"}」要寫成 owner/repo，不是網址：${m[2]}`],
  [/^owners must be owner names: (".*")$/, (m) => `「擁有者」只填使用者或組織的名稱：${m[1]}`],
  [/^url and bot_username are required when enabled$/, () => "啟用前要先填網址與 Bot 帳號"],
  [/^set gitlab\.projects or gitlab\.groups$/, () => "啟用前要先填「專案」或「群組」"],
  // SSH 登入 (web_ssh.rs)
  [/^no SSH host key from this host; check the host and port, or use `uran ssh add`$/, () => "抓不到這台主機的 SSH 指紋：確認主機與 port，或在終端機用 uran ssh add"],
  [/^ssh-keyscan is not installed on this computer; use `uran ssh add`$/, () => "這台電腦沒有 ssh-keyscan：在終端機用 uran ssh add"],
  [/^(\S+) already exists; remove it first or choose another name$/, (m) => `已有 ${m[1]}：換一個名稱，或先移除它`],
  [/^no SSH key (\S+)$/, (m) => `${m[1]} 已經移除`],
  [/^the key has a passphrase, which the signing container cannot ask for; use a dedicated key without one$/, () => "這把 key 有密語，uran 不能使用：請用沒有密語的專用 key"],
  [/^not an OpenSSH private key/, () => "不是 OpenSSH 格式的私鑰"],
  [/^the private key is incomplete or damaged; copy the whole file$/, () => "私鑰不完整：請重新複製整個檔案"],
  [/^the private key is too long$/, () => "私鑰太長"],
  [/^(\S+) already uses this key in (\S+)$/, (m) => `${m[1]} 已使用這把 key，請換一把`],
  [/^cannot read the SSH key (\S+); replace it$/, () => "私鑰讀不到：請換一把 key"],
  [/^the host changed; check its fingerprint first$/, () => "主機已經不同：關閉後重新修改"],
  [/^(\S+) has several destinations; use `uran ssh set`$/, (m) => `${m[1]} 有多個主機：在終端機用 uran ssh set 修改`],
  [/^nothing changed: /, () => "沒有修改：停不下舊的 key，請再試一次"],
  [/^unsupported key type; use ed25519, ECDSA or RSA$/, () => "不支援這種 key：請用 ed25519、ECDSA 或 RSA"],
  [/^environment (\S+) is starting; try again$/, (m) => `環境 ${m[1]} 正在啟動，請稍後再試`],
  [/^removed, but the private key file is still there; run `uran ssh remove (\S+)`$/, (m) => `已移除，但私鑰的檔案刪不掉：在終端機執行 uran ssh remove ${m[1]}`],
  [/^removed, but the key may stay usable for up to 30 seconds$/, () => "已移除，但這把 key 最多 30 秒內可能還能使用"],
  [/^paused, but the key may stay usable for up to 30 seconds$/, () => "已暫停，但這把 key 最多 30 秒內可能還能使用"],
  // 給 Agent 的 secret (env_secrets.rs)
  [/this name is used by the system, uran or the container engine; choose another one/, () => "系統、uran 或容器引擎已使用這個名稱，請換一個"],
  [/^(\S+) already exists in (\S+); replace its value instead$/, (m) => `已有 ${m[1]}：請改用「修改」`],
  [/^no secret (\S+) in (\S+)$/, (m) => `${m[1]} 已經移除`],
  [/^at most ([0-9]+) secrets$/, (m) => `每個環境最多 ${m[1]} 個 Secret`],
  // 給 Agent 的機密檔案 (env_secret_files.rs)
  [/^(\S+) already exists in (\S+); replace it instead$/, (m) => `已有 ${m[1]}：請改用「修改」`],
  [/^no secret file (\S+) in (\S+)$/, (m) => `${m[1]} 已經移除`],
  [/^the file must have 1 byte to 64 KiB$/, () => "檔案不能是空的，最大 64 KiB"],
  [/^the secret files of (\S+) have too many values to mask \(at most ([0-9]+), 16 KiB together\)/, (m) => `${m[1]} 的檔案要遮蔽的值太多 (最多 ${m[2]} 個，合計 16 KiB)：少勾幾個，或換小一點的檔案`],
  [/^the secret files of all environments have too many values to compare in pushes \(at most ([0-9]+)\)/, (m) => `所有環境的檔案要遮蔽的值合計太多 (最多 ${m[1]} 個)：少勾幾個，或換小一點的檔案`],
  [/another file differs only in case/, () => "已有只差大小寫的檔名"],
  [/at most ([0-9]+) secret files$/, (m) => `每個環境最多 ${m[1]} 個檔案`],
  [/^the dependency check is off \(sca\.enabled\)$/, () => "設定關閉了套件檢查"],
  [/^the dependency check service \(cressida\) is not running or timed out$/, () => "套件檢查的服務沒有執行，或查太久"],
  // 主機之間的記憶 (memories.rs)
  [/^it changed since you opened it; look at it again$/, () => "你看過之後又改了，請重看一次"],
  [/^memory is being synced; try again in a moment/, () => "正在同步記憶，請稍後再試"],
  [/^the memory of (\S+) is larger than 4 MiB$/, (m) => `${m[1]} 的記憶超過 4 MiB`],
  [/^(\S+) has more than ([0-9]+) memory files; remove some$/, (m) => `${m[1]} 的記憶檔超過 ${m[2]} 個，請刪除一些`],
  // Agent 頁的記憶 (agent_memory.rs)
  [/^the memory changed after it was loaded/, () => "這份記憶剛才被改過 (可能是 Agent 自己改的)，所以沒有動到它。讀入最新內容後再試"],
  [/^the agent is working; change its memory/, () => "Agent 正在工作，這時改會和它互相覆蓋。等它做完再試"],
  [/^cannot back up (?:memory\/)?(.+?\.md): /, (m) => `無法備份 ${m[1]} (讀不到，或記憶合計超過 16 MiB)，所以沒有開始整理。先刪除它再試`],
  [/^no memory file (.+)$/, (m) => `${m[1]} 已經不在了`],
  [/^this memory file cannot be read as text/, () => "讀不到內容：超過 256 KiB，或不是一般的文字檔"],
  // 資料庫的一主一備 (db_choice.rs、db_pair.rs)
  [/^uran has not checked the other database yet/, () => "還沒看到另一台的資料庫。確認兩台的 uran 都在執行，一分鐘後再試"],
  [/^decide this on the computer that added the other one/, () => "請在 manager 操作"],
  [/^the database already has a standby/, () => "已經有備庫了，要換一台先停止複製"],
  [/^the database has no standby/, () => "沒有備庫，請重新整理"],
  [/^the database is paired with another computer/, () => "備庫已經換成別台，請重新整理"],
  [/^the database here is already the primary$|^that database is already the primary$/, () => "已經是主庫了"],
  [/^the copy is not complete/, () => "還沒複製完，不能切換"],
  [/^the primary is connected/, () => "主庫已經連上，不必升級。要換主庫，在 manager 操作"],
  [/^the other computer is not connected$/, () => "另一台沒有連上"],
  [/^there is nothing to choose/, () => "已經恢復成一主一備，不用選了"],
  [/^both databases have changes of their own/, () => "兩台都寫過，先選一台的資料留下"],
  [/^the standby is not copying right now/, () => "備庫沒有接上主庫，現在切換會遺失資料"],
  [/^the standby did not receive everything/, () => "備庫沒有收完，主庫沒有換"],
  [/^the last change of the database is still running$/, () => "上一個動作還在做，請稍候"],
  [/^the database is shared with another computer/, () => "資料庫有備庫，要先停止複製才能停用"],
  [/^the database here is not running/, () => "資料庫沒有在執行"],
  [/^the database of (\S+) is not running(?:: (.+))?$/, (m) => `${m[1]} 的資料庫沒有在執行${m[2] ? `：${m[2]}` : ""}`],
  [/^this computer is (\S+) and (\S+) is (\S+); both computers need the same CPU architecture$/, (m) => `CPU 架構不同，不能複製：manager 是 ${m[1]}，${m[2]} 是 ${m[3]}`],
  [/^this computer has PostgreSQL ([0-9]+) and (\S+) has ([0-9]+)/, (m) => `PostgreSQL 的版本不同：manager 是 ${m[1]}，${m[2]} 是 ${m[3]}。兩台都更新 uran 後再試`],
  [/^the other computer no longer keeps a copy/, () => "另一台已停止複製，要再設一次備庫"],
  [/^the standby stopped copying again/, () => "備庫重新複製後又停了。看兩台的 uran logs db"],
  [/^neither database is the primary/, () => "兩台都是備庫，選一台當主庫"],
  [/^the connection was lost$/, () => "連線中斷，連上後會再試"],
  [/^the database here is already paired with another computer/, () => "它已經和別的主機配對，先在它那裡停止複製"],
  // MCP Server (env_mcp.rs)
  [/^(\S+) already exists in (\S+); remove it first to change it$/, (m) => `已有 ${m[1]}：要換網址請先移除它`],
  [/^the MCP server (\S+) of (\S+) signs in with (\S+); remove the server first$/, (m) => `MCP Server ${m[1]} 用 ${m[3]} 登入：先移除 ${m[1]}`],
  [/^the secret (\S+) of (\S+) is paused; resume it first$/, (m) => `${m[1]} 已暫停：先在「Agent 的 Secret」恢復`],
  // 掃描的規則
  [/^the scan rule "(.*)" already exists$/, (m) => `已有「${m[1]}」，請換一個名稱`],
  [/^no scan rule "(.*)"$/, (m) => `「${m[1]}」已經移除，請重新整理`],
  [/^at most ([0-9]+) scan rules$/, (m) => `最多 ${m[1]} 條規則`],
  [/^the rule contains a configured secret; .*$/, () => "這裡面有已設定的 Secret。uran 已經會遮蔽 Secret，不用另外加規則"],
  [/^(?:tool_scan\.rules\.".*?": )?invalid regex: (.+)$/s, (m) => `Regex 寫法不對：${m[1]}`],
  [/^(?:tool_scan\.rules\.".*?": )?the regex matches empty text; .*$/, () => "這個 Regex 連空白都符合，會命中所有內容"],
  [/^(?:tool_scan\.rules\.".*?": )?the (?:regex|pattern) is too (?:large|costly)$/, () => "Regex 太大，請寫短一點"],
  [/^no MCP server (\S+) in (\S+)$/, (m) => `${m[1]} 已經移除`],
  [/^no secret (\S+) in (\S+); add it first$/, (m) => `${m[2]} 沒有 ${m[1]}：先在「Agent 的 Secret」新增`],
  [/^at most ([0-9]+) MCP servers$/, (m) => `每個環境最多 ${m[1]} 個 MCP Server`],
  [/^(\S+): this name is used by uran or Claude Code; choose another one$/, () => "uran 或 Claude Code 已使用這個名稱，請換一個"],
  [/^already exists$/, () => "已存在"],
  [/^must not be blank$/, () => "不可空白"],
  [/^too long$/, () => "太長"],
  [/^must be at most ([0-9]+) characters$/, (m) => `最多 ${m[1]} 個字元`],
  [/^must be at most ([0-9]+) bytes$/, (m) => `最多 ${m[1]} bytes`],
  [/^must be ([0-9]+)-([0-9]+) characters$/, (m) => `需為 ${m[1]}–${m[2]} 個字元`],
  [/^must be a positive integer$/, () => "需為正整數"],
  [/^must be a JSON object$/, () => "需為 JSON 物件"],
  [/^the (event has no such image|image has no such part)$/, () => "找不到這張圖片"],
  [/^not found$/, () => "找不到 (可能已刪除)"],
  [/^is not running$/, () => "沒有在執行"],
  [/^the file was changed after the page was loaded \(for example by the agent\); reload the page and apply your edits again$/, () => "檔案在開頁之後被改過 (例如 Agent 自己修改)，沒有儲存：重新整理頁面後再修改"],
  [/^no such (agent|chat|question|branch or tag)$/, (m) => `找不到${({ agent: " Agent", chat: "對話 (可能已刪除：封存後保留 30 天)", question: "提問", "branch or tag": "分支或 tag" } as Record<string, string>)[m[1]!]}`],
  [/^unknown (field|setting|parameter|task)$/, (m) => `不認得的${({ field: "欄位", setting: "設定", parameter: "參數", task: "任務" } as Record<string, string>)[m[1]!]}`],
];

/** 錯誤是關於轉送的 HTTPS 名稱 (core 沒有附欄位) */
export const isHttpsNameError = (message: string): boolean => /^(?:\S+\.localhost is |HTTPS name )/.test(message);

/** 錯誤是關於轉送的主機 port (core 沒有附欄位) */
export const isHostPortError = (message: string): boolean => /^(?:port [0-9]+ is |(?:host )?ports below 1024 )/.test(message);

/**
 * 操作失敗的訊息 → 中文。訊息可帶欄位前綴 (`<欄位>: <訊息>`，欄位為 ASCII 的名稱)，前綴保留。
 * 回傳 null：不認得 (照原文顯示)
 */
export function errorText(message: string): string | null {
  for (const [re, f] of HOST_ERROR) {
    const x = re.exec(message);
    if (x) return f(x);
  }
  // oberon 的錯誤由 core 加上 `oberon: `
  const m = /^([A-Za-z0-9_.[\]-]{1,64}): (.+)$/.exec(message.replace(/^oberon: /, ""));
  const [prefix, body] = m?.[1] === "conflict" ? ["", m[2]!] : m ? [`${m[1]}：`, m[2]!] : ["", message.replace(/^oberon: /, "")];
  for (const [re, f] of ERROR) {
    const x = re.exec(body);
    if (x) return prefix + f(x);
  }
  return null;
}
