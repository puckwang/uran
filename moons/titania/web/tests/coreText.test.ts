import { describe, expect, it } from "vitest";
import chatRs from "../../../../core/src/commands/chat.rs?raw";
import taskRunRs from "../../../../core/src/commands/task_run.rs?raw";
import threadsRs from "../../../../core/src/commands/threads.rs?raw";
import webChatsRs from "../../../../core/src/commands/web_chats.rs?raw";
import mcpRs from "../../../miranda/src/mcp.rs?raw";
import daemonRs from "../../../../core/src/commands/daemon.rs?raw";
import webAgentsRs from "../../../../core/src/commands/web_agents.rs?raw";
import { notLoaded } from "../src/pages/Agents";
import { errorText, maybeApplied, openTaskOf, isHostPortError, hostEventLabel, noticeText, reasonText, resultText, toolLabel } from "../src/lib/coreText";
import { formatNumber, withDays } from "../src/lib/format";
import { serviceRole } from "../src/lib/services";

describe("core 的代碼與訊息 → 中文", () => {
  it("立即開始被拒：不受信任、沒有開任務佇列", () => {
    expect(webChatsRs).toContain("task {} is untrusted: confirm that you want to start it");
    expect(errorText("task 16 is untrusted: confirm that you want to start it")).toContain("任務 #16 不受信任");
    expect(daemonRs).toContain("{agent} has the task queue off; turn it on first (uran agent {agent} --modes …,tasks or the Agent page)");
    expect(errorText("main has the task queue off; turn it on first (uran agent main --modes …,tasks or the Agent page)")).toBe("main 沒有開任務佇列：先在「設定 → 工作模式」開啟");
  });
  it("失敗原因：只翻譯第一行", () => {
    expect(resultText("task: timed out after 60 minutes")).toBe("逾時 (60 分)");
    expect(resultText("task: timed out after 60 minutes\nstopped")).toBe("逾時 (60 分)\nstopped");
    expect(resultText("需要修改：\n- 補測試")).toBe("需要修改：\n- 補測試");
  });
  it("Agent 的 CLAUDE.md 沒有讀入：說明不當成內容", () => {
    expect(webAgentsRs).toContain('"\\u{FFFD} uran: CLAUDE.md is not loaded"');
    for (const why of ["is locked by a decoy file (uran decoy ack)", "is not running", "could not be checked"]) expect(webAgentsRs).toContain(`"${why}"`);
    const text = (why: string) => `\uFFFD uran: CLAUDE.md is not loaded: the container of environment web ${why}. It is shown after a session of this agent starts; saving this text is refused.`;
    expect(notLoaded(text("is not running"))).toBe("環境的容器沒在執行");
    expect(notLoaded(text("is locked by a decoy file (uran decoy ack)"))).toBe("環境因誘餌檔被碰到而鎖住");
    expect(notLoaded(text("could not be checked"))).toBe("無法確認環境的容器是否在執行");
    expect(notLoaded("# CLAUDE.md is not loaded")).toBeNull();
    expect(notLoaded("")).toBeNull();
  });
  it("titania 的固定訊息：沒有連線、逾時、太大、登入到期；轉送的主機 port", () => {
    expect(errorText("uran core is not connected")).toContain("沒有連上 uran core");
    expect(errorText("uran core did not answer in time")).toContain("重新整理確認後再試");
    expect(errorText("request body is too large")).toBe("內容太大，沒有送出");
    expect(errorText("login required")).toBe("登入已到期，剛才的操作沒有完成");
    expect(errorText("invalid CSRF token")).toBe("登入已到期，剛才的操作沒有完成");
    const web = "port 1781 is uran's WebUI port and cannot be forwarded";
    expect(errorText(web)).toBe("主機的 port 1781 由 uran 的 WebUI 使用，不能轉送");
    expect([web, "port 8080 is already forwarded", "host ports below 1024 cannot be used; give a host_port of 1024 or above"].map(isHostPortError)).toEqual([true, true, true]);
    expect(isHostPortError("at most 8 forwards at a time")).toBe(false);
  });

  it("主機稽核的事件：認得的轉中文，不認得的為 null", () => {
    expect(hostEventLabel("settings_changed")).toBe("設定變更");
    expect(hostEventLabel("claude_github_fetch")).toBe("從 GitHub 取得 Claude 設定");
    expect(hostEventLabel("Settings_changed")).toBeNull();
    expect(hostEventLabel("toString")).toBeNull();
  });

  it("MCP tool：去掉 mcp__uran__ 前綴；Bash 等其他 tool 為 null", () => {
    expect(toolLabel("propose_reply")).toBe("提出回覆");
    expect(toolLabel("mcp__uran__mr_versions")).toBe("MR 版本");
    expect(toolLabel("Bash")).toBeNull();
    expect(toolLabel("mcp__other__push")).toBeNull();
    expect(toolLabel("constructor")).toBeNull();
  });

  it("MCP tool：miranda 提供的每個 tool 都有中文名稱", () => {
    const names = [...mcpRs.matchAll(/^ {12}"name": "([a-z_]+)",$/gm)].map((m) => m[1]!);
    names.push(/const PERMISSION_TOOL: &str = "([a-z_]+)";/.exec(mcpRs)![1]!);
    expect(names).toContain("spawn_thread");
    expect(names.length).toBeGreaterThan(40);
    expect(names.filter((n) => toolLabel(n) === null)).toEqual([]);
  });

  it("停止原因：未完成任務的後綴、舊紀錄的 auto: 前綴；不認得的照原文", () => {
    expect(reasonText("task: the agent reported an error: usage limit reached without completing the task")).toBe("agent 回報錯誤：usage limit reached，未完成任務");
    expect(reasonText("timed out after 15 minutes")).toBe("逾時 (15 分)");
    expect(reasonText("auto: the core daemon restarted without completing the task")).toBe("core daemon 重新啟動，未完成任務");
    expect(reasonText("auto: stopped")).toBe("Auto 已停止");
    for (const raw of ["LGTM", "task: something new", "xtask: stopped by the user", "timed out after 15 minutes ago"]) expect(reasonText(raw)).toBe(raw);
  });

  it("停止原因：core 原始碼現在的每個字串都翻得出來", () => {
    // 兩個字串都要在 core：改了字串而沒改這裡的對照時失敗
    const cases: [src: string, literal: string, sent: string, text: string][] = [
      [taskRunRs, '"task: the core daemon restarted"', "task: the core daemon restarted", "core daemon 重新啟動"],
      [taskRunRs, '"task: the agent finished"', "task: the agent finished", "agent 結束但沒有完成任務"],
      [taskRunRs, '"task: lost the agent process"', "task: lost the agent process", "agent 的程序不見了"],
      [taskRunRs, '"task: the task no longer exists"', "task: the task no longer exists", "任務已不存在"],
      [taskRunRs, '"task: the task was cancelled"', "task: the task was cancelled", "任務已取消"],
      [taskRunRs, '"task: the task is no longer claimed by {agent}"', "task: the task is no longer claimed by auto-1", "任務已不由 auto-1 處理"],
      [taskRunRs, '"task: {e}"', "task: timed out after 300 minutes", "逾時 (300 分)"],
      [taskRunRs, '"task: {s}"', "task: stopped by the user", "已由你停止"],
      [taskRunRs, '"{reason} without completing the task"', "task: timed out after 5 minutes without completing the task", "逾時 (5 分)，未完成任務"],
      [chatRs, '"timed out after {} minutes"', "timed out after 5 minutes", "逾時 (5 分)"],
      [chatRs, 'STOPPED_BY_USER: &str = "stopped by the user"', "stopped by the user", "已由你停止"],
      [chatRs, '"the core daemon restarted during this turn"', "the core daemon restarted during this turn", "core daemon 重新啟動"],
      [chatRs, '"the agent reported an error{}"', "the agent reported an error", "agent 回報錯誤"],
      [chatRs, '"the agent exited ({s}){}"', "the agent exited (exit status: 1): no space left", "agent 異常結束 (exit status: 1)：no space left"],
      [chatRs, '"lost the agent process"', "lost the agent process", "agent 的程序不見了"],
      [chatRs, 'START_FAILED: &str = "could not start the agent: "', "could not start the agent: no image", "無法啟動 agent：no image"],
      [chatRs, '"the chat reached its 16 MiB limit, so the rest of the output is not recorded; the turn was stopped"', "the chat reached its 16 MiB limit, so the rest of the output is not recorded; the turn was stopped", "對話到達 16 MiB 上限，之後的輸出不記錄，回合已停止"],
      [threadsRs, '"task {task} was cancelled"', "task 12 was cancelled", "任務 #12 已取消"],
      [webChatsRs, '"could not start the agent: {}"', "could not start the agent: no image", "無法啟動 agent：no image"],
      [webChatsRs, '"could not record the start"', "could not record the start", "無法記錄開始"],
    ];
    for (const [src, literal, sent, text] of cases) {
      expect(src, literal).toContain(literal);
      expect(reasonText(sent), sent).toBe(text);
    }
    // task_run.rs 新增的 `task: …` 也要加進上面 (測試模組與 log 除外)
    const body = taskRunRs.split("#[cfg(test)]")[0]!.replace(/dlog!\([\s\S]*?\);/g, "");
    const all = [...body.matchAll(/"task: [^"\n]*"/g)].map((m) => m[0]).filter((x) => x !== '"task: "');
    expect(all.filter((x) => !cases.some((c) => c[0] === taskRunRs && c[1] === x))).toEqual([]);
  });

  it("通知：主對話的核准、批次分派暫停與放棄；字串與 core 相同，不認得的照原文", () => {
    // Rust 的 `\\` 換行接續不影響：比對各段固定文字
    const flat = (s: string) => s.replace(/\\\n\s+/g, "");
    expect(threadsRs).toContain('"{} approved approval {id} ({}): {} — runs in 30 s unless you cancel"');
    expect(noticeText("lead approved approval 5 (package): npm x 1.0.0\nnew — runs in 30 s unless you cancel")).toBe("主對話 lead 核准 #5 (套件申請)：npm x 1.0.0\nnew");
    expect(threadsRs).toContain('"{} denied approval {id} ({})"');
    expect(noticeText("lead denied approval 5 (package)")).toBe("主對話 lead 拒絕 #5 (套件申請)");
    expect(flat(webChatsRs)).toContain("{agent}: its task turns keep failing right away, so {} dispatched task(s) wait until {until} (see the last failed task for the reason); after fixing it, start one of them yourself: when its turn succeeds, the queue continues");
    expect(noticeText("dev: its task turns keep failing right away, so 3 dispatched task(s) wait until 14:05 (see the last failed task for the reason); after fixing it, start one of them yourself: when its turn succeeds, the queue continues")).toBe("dev 的任務一開始就失敗，佇列中的 3 個任務等到 14:05 再開始 (原因見最近失敗的任務)；修好後自己開始其中一個，成功後佇列就繼續");
    expect(flat(webChatsRs)).toContain("{agent}: gave up starting {} dispatched task(s) ({}{more}) after about 30 minutes: {why}; they stay in the Task List, start them again when it is fixed");
    expect(noticeText("dev: gave up starting 2 dispatched task(s) (4, 7, …) after about 30 minutes: no container engine; they stay in the Task List, start them again when it is fixed")).toBe("dev 的 2 個任務 (#4, #7, …) 約 30 分鐘開始不了，已移出佇列：no container engine。任務還在清單，修好後再開始");
    for (const raw of ["dev ran Bash x (rule y)", "x lead denied approval 5 (package)"]) expect(noticeText(raw)).toBe(raw);
  });

  it("操作失敗的訊息：整句比對，欄位前綴保留；不認得的為 null", () => {
    expect(errorText("minutes: at most 480 minutes")).toBe("minutes：最多 480 分鐘");
    expect(errorText("too many requests; try again in a minute")).toBe("請求太頻繁，請稍後再試");
    expect(errorText("name: already exists")).toBe("name：已存在");
    expect(errorText("not found")).toBe("找不到 (可能已刪除)");
    expect(errorText("no such agent")).toBe("找不到 Agent");
    expect(errorText("no such chat")).toBe("找不到對話 (可能已刪除：封存後保留 30 天)");
    expect(errorText("unknown field")).toBe("不認得的欄位");
    expect(errorText("password: must be 12-128 characters")).toBe("password：需為 12–128 個字元");
    expect(errorText("already exists here")).toBeNull();
    expect(errorText("某個中文錯誤")).toBeNull();
  });

  it("服務的短用途", () => {
    expect(serviceRole("portia")).toBe("套件 proxy");
    expect(serviceRole("agent-env-web")).toBe("Agent");
    expect(serviceRole("agent-env-")).toBeNull();
    expect(serviceRole("hasOwnProperty")).toBeNull();
  });
});

describe("數字與時間", () => {
  it("千分位", () => {
    expect(formatNumber(1290)).toBe("1,290");
    expect(formatNumber(1_234_567.5)).toBe("1,234,567.5");
    expect(formatNumber(0)).toBe("0");
    expect(formatNumber(NaN)).toBe("—");
    expect(formatNumber(null)).toBe("—");
  });

  it("依日期分組：日期改變時才有標題列，列內只有時間；讀不出的照原文", () => {
    // 本地時間建構，避免時區影響
    const iso = (y: number, mo: number, d: number, h: number, mi: number, s: number) => new Date(y, mo - 1, d, h, mi, s).toISOString();
    const rows = [iso(2026, 12, 10, 17, 0, 35), iso(2026, 12, 10, 9, 5, 1), "bad", iso(2026, 12, 9, 23, 59, 59)];
    expect(withDays(rows, (r) => r).map(({ day, time }) => [day, time])).toEqual([
      ["2026-12-10", "17:00:35"],
      [null, "09:05:01"],
      [null, "bad"],
      ["2026-12-09", "23:59:59"],
    ]);
  });
});

describe("GitLab 操作的訊息", () => {
  it("oberon 的前綴剝掉後照樣翻譯", () => {
    expect(errorText("oberon: conflict: changed on GitLab since it was opened; reload")).toMatch(/^GitLab 上已有更新/);
    expect(errorText("oberon: something else")).toBeNull();
  });

  it("結果不明的說明可能已生效；確定沒有執行的不算", () => {
    for (const s of [
      "oberon: POST /projects/7/merge_requests/3/notes: HTTP 502 (temporary, not retried: may have been applied)",
      "PUT /projects/7/merge_requests/3: HTTP 504 (after a retry: may have been applied)",
      "POST /x: connection reset (may have been applied)",
      "oberon: oberon did not answer in time",
      "oberon disconnected",
      "uran core did not answer in time",
    ]) {
      expect(maybeApplied(s), s).toBe(true);
      expect(errorText(s), s).toContain("可能已");
    }
    expect(maybeApplied("oberon: POST /x: HTTP 403")).toBe(false);
    expect(maybeApplied("oberon is not connected")).toBe(false);
  });

  it("已有進行中的任務：取得編號；其他訊息為 null", () => {
    expect(openTaskOf("task 12 is already open for this merge request")).toBe(12);
    expect(openTaskOf("task 7 is already open for the same issue")).toBe(7);
    expect(openTaskOf("task 7 is done")).toBeNull();
    expect(errorText("task 12 is already open for this merge request")).toBe("這個 MR 已有進行中的任務 #12，沒有另外建立");
  });

  it("由 Issue 建立 MR：分支已存在、分支建立後 MR 失敗", () => {
    expect(errorText("oberon: branch uran/1-x already exists")).toContain("換一個分支名稱");
    const s = errorText("oberon: branch uran/1-x was created, but the merge request was not: POST /m: HTTP 409; create it on GitLab or use another branch name");
    expect(s).toContain("分支 uran/1-x 已建立，但 MR 沒有建立 (POST /m: HTTP 409)");
  });
});
