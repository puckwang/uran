import { describe, expect, it } from "vitest";
import chatRs from "../../../../core/src/commands/chat.rs?raw";
import taskRunRs from "../../../../core/src/commands/task_run.rs?raw";
import threadsRs from "../../../../core/src/commands/threads.rs?raw";
import webChatsRs from "../../../../core/src/commands/web_chats.rs?raw";
import chatReplyRs from "../../../../core/src/commands/chat_reply.rs?raw";
import protoSchedulesRs from "../../proto/src/schedules.rs?raw";
import mcpRs from "../../../miranda/src/mcp.rs?raw";
import daemonRs from "../../../../core/src/commands/daemon.rs?raw";
import chatsRs from "../../../../core/src/chats.rs?raw";
import githubRs from "../../../../core/src/github.rs?raw";
import configRs from "../../../../core/src/config.rs?raw";
import envMcpRs from "../../../../core/src/commands/env_mcp.rs?raw";
import webSshRs from "../../../../core/src/commands/web_ssh.rs?raw";
import policyRs from "../../../../core/src/commands/policy.rs?raw";
import oberonRs from "../../../../core/src/commands/oberon.rs?raw";
import webRs from "../../../../core/src/commands/web.rs?raw";
import webReviewRs from "../../../../core/src/commands/web_review.rs?raw";
import schedulesCmdRs from "../../../../core/src/commands/schedules.rs?raw";
import watchesRs from "../../../../core/src/commands/watches.rs?raw";
import schedulesRs from "../../../../core/src/schedules.rs?raw";
import webAgentsRs from "../../../../core/src/commands/web_agents.rs?raw";
import { notLoaded } from "../src/pages/Agents";
import { errorText, maybeApplied, openTaskOf, isHostPortError, isHttpsNameError, hostEventLabel, noticeText, reasonText, resultText, scheduleNote, toolLabel } from "../src/lib/coreText";
import { formatNumber, withDays } from "../src/lib/format";
import { serviceInfo } from "../src/lib/services";
import { withoutTests } from "./rust";

describe("core 的代碼與訊息 → 中文", () => {
  it("啟用 GitHub、GitLab 時少填或填錯的欄位", () => {
    for (const s of ["app_id is required when enabled", "set github.repos or github.owners", "{name} must be {form}: {x:?}"]) expect(githubRs).toContain(s);
    for (const s of ["url and bot_username are required when enabled", "set gitlab.projects or gitlab.groups"]) expect(configRs).toContain(s);
    expect(errorText("github: app_id is required when enabled")).toBe("github：啟用前要先填 App ID");
    expect(errorText("github: set github.repos or github.owners")).toBe("github：啟用前要先填「Repo」或「擁有者」");
    expect(errorText('github: repos must be owner/repo: "https://github.com/o/r"')).toBe('github：「Repo」要寫成 owner/repo，不是網址："https://github.com/o/r"');
    expect(errorText('github: exclude must be owner/repo: "x"')).toContain("「排除的 repo」");
    expect(errorText('github: owners must be owner names: "a/b"')).toContain("「擁有者」");
    expect(errorText("gitlab: url and bot_username are required when enabled")).toBe("gitlab：啟用前要先填網址與 Bot 帳號");
    expect(errorText("gitlab: set gitlab.projects or gitlab.groups")).toContain("「專案」或「群組」");
  });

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
    // HTTPS 轉送
    const used = "app.localhost is already used by port 5173 of environment default; pick another name";
    expect(errorText(used)).toBe("app.localhost 已由 default 的 port 5173 使用，請換一個名稱");
    expect(errorText(`${used} (not approved: approval 34 is still pending)`)).toContain("先停止那個轉送，再核准一次");
    expect(errorText("uran.localhost is used by the WebUI (web.hostname); pick another name")).toBe("uran.localhost 由 WebUI 使用，請換一個名稱");
    expect(errorText("port 1782 is already forwarded, but HTTPS forwards need it; change web.dev_port")).toContain("已由其他轉送使用");
    expect(errorText("port 1782 is the WebUI's (web.port), but HTTPS forwards need it; change web.dev_port")).toContain("已由 WebUI 使用");
    expect([used, "uran.localhost is used by the WebUI (web.hostname); pick another name", "port 8080 is already forwarded"].map(isHttpsNameError)).toEqual([true, true, false]);
    const full = "environment default already has 16 permanent forwards, the maximum (3000, 5173); the user has to stop one first";
    expect(errorText(full)).toBe("Environment default 的永久轉送已滿 16 個 (3000, 5173)：先到「設定 → 管理環境」停止一個");
    expect(errorText(`${full} (not approved: approval 34 is still pending)`)).toBe(`${errorText(full)}，再核准一次`);
    expect(errorText("port 5173 is used by the permanent forward of the database (db.forward) (not approved: approval 34 is still pending)")).toBe("主機的 port 5173 由資料庫的永久轉送使用：先到「設定 → 資料庫」停止，再核准一次");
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
      [taskRunRs, '"task: the task was started again"', "task: the task was started again", "任務已重新開始"],
      [taskRunRs, '"task: the task is no longer claimed by {agent}"', "task: the task is no longer claimed by auto-1", "任務已不由 auto-1 處理"],
      [taskRunRs, '"task: {e}"', "task: timed out after 300 minutes", "逾時 (300 分)"],
      [taskRunRs, '"task: {s}"', "task: stopped by the user", "已由你停止"],
      [taskRunRs, '"{reason} without completing the task"', "task: timed out after 5 minutes without completing the task", "逾時 (5 分)，未完成任務"],
      [chatRs, '"timed out after {} minutes"', "timed out after 5 minutes", "逾時 (5 分)"],
      [chatRs, 'STOPPED_BY_USER: &str = "stopped by the user"', "stopped by the user", "已由你停止"],
      [chatRs, 'STOPPED_BY_COORDINATOR: &str = "stopped by the coordinator chat"', "stopped by the coordinator chat", "已由主對話停止"],
      [chatRs, '"the core daemon restarted during this turn"', "the core daemon restarted during this turn", "core daemon 重新啟動"],
      [chatRs, '"the agent reported an error{}"', "the agent reported an error", "agent 回報錯誤"],
      [chatRs, '"the agent exited ({s}){}"', "the agent exited (exit status: 1): no space left", "agent 異常結束 (exit status: 1)：no space left"],
      [chatRs, '"lost the agent process"', "lost the agent process", "agent 的程序不見了"],
      [chatRs, 'START_FAILED: &str = "could not start the agent: "', "could not start the agent: no image", "無法啟動 agent：no image"],
      [threadsRs, '"task {task} was cancelled"', "task 12 was cancelled", "任務 #12 已取消"],
      [webChatsRs, '"could not start the agent: {}"', "could not start the agent: no image", "無法啟動 agent：no image"],
      [webChatsRs, '"could not record the start"', "could not record the start", "無法記錄開始"],
    ];
    for (const [src, literal, sent, text] of cases) {
      expect(src, literal).toContain(literal);
      expect(reasonText(sent), sent).toBe(text);
    }
    // task_run.rs 新增的 `task: …` 也要加進上面 (測試模組與 log 除外)
    const body = withoutTests(taskRunRs).replace(/dlog!\([\s\S]*?\);/g, "");
    const all = [...body.matchAll(/"task: [^"\n]*"/g)].map((m) => m[0]).filter((x) => x !== '"task: "');
    expect(all.filter((x) => !cases.some((c) => c[0] === taskRunRs && c[1] === x))).toEqual([]);
  });

  it("通知：主對話的核准、批次分派暫停與放棄；字串與 core 相同，不認得的照原文", () => {
    // Rust 的 `\\` 換行接續不影響：比對各段固定文字
    const flat = (s: string) => s.replace(/\\\n\s+/g, "");
    for (const s of ['"{who} approved {label}: "', '" — {when}"', '"runs in {secs} s unless you cancel"', '"runs in {secs} s unless you deny it in that thread"', '"approval {id} ({})"', '"the permission prompt for {} of thread \\"{}\\""', '"{} could not approve {}: {why}"', '"only a chat running on Opus or Fable may approve (conduct.approve_model)"', '"it expires before the approval would take effect"', '"{who} stopped thread \\"{title}\\""', '"{label} was not approved automatically and waits for your decision"', '"the permission prompt for {}"']) expect(threadsRs, s).toContain(s);
    expect(noticeText("lead approved approval 5 (package): npm x 1.0.0\nnew — runs in 30 s unless you cancel")).toBe("主對話 lead 核准 #5 (套件申請)：npm x 1.0.0\nnew");
    expect(noticeText('lead stopped thread "Fix "x""', "parent")).toBe('主對話 lead 停止了 Thread「Fix "x"」');
    expect(noticeText("the Claude settings of environment web are ready for review", "claude_review")).toBe("環境 web 的 Claude 設定改好了，等你檢視");
    expect(noticeText('dev changed its own model: null → "opus"', "tuned")).toBe("Agent dev 改了自己的模型：預設 → opus");
    expect(noticeText("dev changed its own parallel: 1 → 3", "tuned")).toBe("Agent dev 改了自己的並行數：1 → 3");
    // 立即生效與拒絕不再通知：升級前留下的通知仍要看得懂
    expect(noticeText("lead approved approval 5 (package): npm x — takes effect now")).toBe("主對話 lead 核准 #5 (套件申請)：npm x");
    expect(noticeText('lead approved the permission prompt for Bash of thread "Fix": {"command": "ls"} — runs in 45 s unless you deny it in that thread')).toBe('主對話 lead 允許 Thread「Fix」執行 Bash：{"command": "ls"} (45 秒後生效，可在 Thread 拒絕)');
    // 太長而切掉結尾的 (舊資料)
    expect(noticeText("lead approved approval 5 (package): npm x ⏎ y")).toBe("主對話 lead 核准 #5 (套件申請)：npm x ⏎ y");
    expect(noticeText('lead approved the permission prompt for Bash of thread "Fix": ls — runs i')).toBe("主對話 lead 允許 Thread「Fix」執行 Bash：ls — runs i");
    expect(noticeText('lead denied the permission prompt for Bash of thread "Fix"')).toBe("主對話 lead 拒絕 Thread「Fix」執行 Bash");
    expect(noticeText("main: a turn is waiting and starts by itself: the environment is waiting to be rebuilt: the agent container of default has unexpected mounts", "held")).toBe("main 的回合在等容器，可以用時自動開始：Environment 的容器要重建，正等執行中的 session 結束");
    expect(noticeText("main: a turn is waiting and starts by itself: the environment is waiting to be rebuilt: the agent container of default has unexpected mounts or managed settings (uran-agent: /x: could not be checked (timed out after 15s)); 5 session(s) are open, so it is kept. It is recreated when they end", "held")).toBe("main 的回合在等容器，可以用時自動開始：Environment 的容器要重建，正等執行中的 session 結束。原因：uran-agent: /x: could not be checked (timed out after 15s)");
    expect(noticeText("main: a turn is waiting and starts by itself: the environment is not ready: docker failed", "held")).toBe("main 的回合在等容器，可以用時自動開始：Environment 的容器起不來：docker failed");
    const stopped = "background work left by the turn was stopped after 10 idle minutes (web.background_minutes); use uran-bg to keep a process running";
    expect(noticeText(stopped)).toBe("回合結束後，背景工作閒置 10 分鐘，已停止。要繼續執行的程式請用 uran-bg 啟動");
    expect(noticeText(`main: ${stopped}: npm run dev | sleep 9`, "background")).toBe("main：回合結束後，背景工作閒置 10 分鐘，已停止：npm run dev | sleep 9。要繼續執行的程式請用 uran-bg 啟動");
    // 別種通知含同樣的文字：不套用
    expect(noticeText(`main: ${stopped}`, "wake")).toBe(`main: ${stopped}`);
    expect(noticeText("approval 5 (package) was not approved automatically and waits for your decision")).toBe("#5 (套件申請) 沒有自動核准，請自行決定");
    expect(noticeText("the permission prompt for Bash was not approved automatically and waits for your decision")).toBe("Bash 的權限詢問沒有自動核准，請自行決定");
    expect(noticeText("lead denied approval 5 (package)")).toBe("主對話 lead 拒絕 #5 (套件申請)");
    expect(noticeText("lead could not approve approval 5 (package): only a chat running on Opus or Fable may approve (conduct.approve_model)")).toBe("主對話 lead 不能核准 #5 (套件申請)，請自行決定：主對話的模型不是 Opus 或 Fable");
    expect(noticeText('lead could not approve the permission prompt for Bash of thread "a": b": it expires before the approval would take effect')).toBe('主對話 lead 不能允許 Thread「a": b」執行 Bash，請自行決定：生效前就會逾時');
    expect(noticeText("lead could not approve approval 5 (package): package is not in agents.lead.approves (or not in that of a coordinator above), or cannot be shown in full")).toBe("主對話 lead 不能核准 #5 (套件申請)，請自行決定：不在「代你核准」的範圍，或內容無法完整顯示");
    expect(flat(webChatsRs)).toContain("{agent}: its task turns keep failing right away, so {} dispatched task(s) wait until {until} (see the last failed task for the reason); after fixing it, start one of them yourself: when its turn succeeds, the queue continues");
    expect(noticeText("dev: its task turns keep failing right away, so 3 dispatched task(s) wait until 14:05 (see the last failed task for the reason); after fixing it, start one of them yourself: when its turn succeeds, the queue continues")).toBe("dev 的任務一開始就失敗，佇列中的 3 個任務等到 14:05 再開始 (原因見最近失敗的任務)；修好後自己開始其中一個，成功後佇列就繼續");
    expect(flat(webChatsRs)).toContain("{agent}: gave up starting {} dispatched task(s) ({}{more}) after about 30 minutes: {why}; they stay in the Task List, start them again when it is fixed");
    expect(noticeText("dev: gave up starting 2 dispatched task(s) (4, 7, …) after about 30 minutes: no container engine; they stay in the Task List, start them again when it is fixed")).toBe("dev 的 2 個任務 (#4, #7, …) 約 30 分鐘開始不了，已移出佇列：no container engine。任務還在清單，修好後再開始");
    for (const raw of ["dev ran Bash x (rule y)", "x lead denied approval 5 (package)"]) expect(noticeText(raw)).toBe(raw);
  });

  it("通知：Agent 寫的標題與內容不能讓一種通知看起來像另一種", () => {
    const wake = 'a: the wake "b" could not start and was dropped: ok';
    const permit = `main approved the permission prompt for Bash of thread "${wake}": ls — runs in 30 s unless you deny it in that thread`;
    const ask = `main approved approval 5 (ask): ${wake} — runs in 30 s unless you cancel`;
    const gone = `main approved approval 5 (push): ok: the wake "b" could not start and was dropped: no engine`;
    for (const kind of [undefined, "parent"]) {
      expect(noticeText(permit, kind)).toBe(`主對話 main 允許 Thread「${wake}」執行 Bash：ls (30 秒後生效，可在 Thread 拒絕)`);
      expect(noticeText(ask, kind)).toMatch(/^主對話 main 核准 #5 .*the wake "b" could not start/);
      expect(noticeText(`main denied the permission prompt for Bash of thread "${wake}"`, kind)).toBe(`主對話 main 拒絕 Thread「${wake}」執行 Bash`);
    }
    // 反過來：對話標題寫成代核准，喚醒的通知不能看起來像核准
    expect(noticeText(gone, "wake")).toBe("main approved approval 5 (push): ok：喚醒「b」無法開始，已取消：no engine");
    // 也不能看起來像定期排程停了
    const paused = 'schedule 3 "nightly" was paused: ok: the wake "b" could not start and was dropped: no engine';
    expect(noticeText(paused, "wake")).toBe('schedule 3 "nightly" was paused: ok：喚醒「b」無法開始，已取消：no engine');
    // 其他種類 (內容由 Agent 決定) 照原文
    for (const kind of ["draft", "action", "rule", "constructor"]) expect(noticeText(ask, kind)).toBe(ask);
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

  it("操作失敗的訊息：網路白名單、立即開始與對話的拒絕；core 原始碼的字串都翻得出來", () => {
    const cases: [src: string, literal: string, sent: string, text: string][] = [
      [policyRs, '"{domain} is paused; resume it to allow it again (`uran network resume {domain}`)"', "a.example.com is paused; resume it to allow it again (`uran network resume a.example.com`)", "a.example.com 已暫停：在清單按「恢復」"],
      [policyRs, '"{domain} is not in the allowlist"', ".example.com is not in the allowlist", ".example.com 已不在白名單"],
      [policyRs, '"{domain} is required by Claude Code and cannot be removed"', "api.anthropic.com is required by Claude Code and cannot be removed", "api.anthropic.com 是 Claude Code 必要的網域，不能移除"],
      [policyRs, '"{domain} is required by Claude Code and cannot be paused"', "api.anthropic.com is required by Claude Code and cannot be paused", "api.anthropic.com 是 Claude Code 必要的網域，不能暫停"],
      [policyRs, '"{domain} is still allowed by {wide}; pause {wide} first"', "a.x.com is still allowed by .x.com; pause .x.com first", "a.x.com 仍被 .x.com 允許：先暫停 .x.com"],
      [policyRs, 'Err("is already paused")', "x.com is already paused", "x.com 已經是暫停"],
      [policyRs, 'Err("is not paused")', "npm @types/node is not paused", "npm @types/node 沒有暫停"],
      [policyRs, '"{0} {name} is paused; resume it to allow it again (`uran package resume {0} {name}`)"', "npm vue is paused; resume it to allow it again (`uran package resume npm vue`)", "npm vue 已暫停：在清單按「恢復」"],
      [policyRs, '"{} {name} is still allowed by {wide}; pause {wide} first"', "npm @types/node is still allowed by @types/*; pause @types/* first", "npm @types/node 仍被 @types/* 允許：先暫停 @types/*"],
      [policyRs, '"{} {name} is not in the allowlist"', "npm vue is not in the allowlist", "npm vue 已不在白名單"],
      [envMcpRs, '"the secret {s} of {env} is paused; resume it first"', "the secret A_TOKEN of web is paused; resume it first", "A_TOKEN 已暫停：先在「Agent 的 Secret」恢復"],
      [webSshRs, '"paused, but the key may stay usable for up to 30 seconds"', "paused, but the key may stay usable for up to 30 seconds", "已暫停，但這把 key 最多 30 秒內可能還能使用"],
      [webChatsRs, '"task {} is not waiting in the queue"', "task 5 is not waiting in the queue", "任務 #5 已不在佇列 (可能已由 Agent 接手、完成或取消)"],
      [webChatsRs, '"task {} is assigned to {other}"', "task 5 is assigned to dev", "任務 #5 已指派給 dev"],
      [webChatsRs, '"task {} cannot be started from the WebUI"', "task 5 cannot be started from the WebUI", "任務 #5 不能在 WebUI 開始"],
      [taskRunRs, '"held (waiting for the user\'s answer: uran task questions)"', "task 5 is held (waiting for the user's answer: uran task questions)", "任務 #5 保留中：等你回答提問"],
      [taskRunRs, '"held (waiting for the user\'s approval)"', "task 5 is held (waiting for the user's approval)", "任務 #5 保留中：等你核准"],
      [taskRunRs, '"held (checking the item on GitLab; it starts after the check)"', "task 5 is held (checking the item on GitLab; it starts after the check)", "任務 #5 正在向 GitLab 確認，確認後才能開始"],
      [webChatsRs, '"the GitLab connector (oberon) is not connected"', "the GitLab connector (oberon) is not connected", "GitLab connector 沒有連線：稍後再試，或以 uran status 確認"],
      [oberonRs, '"oberon (GitLab connector) is not connected"', "oberon (GitLab connector) is not connected", "GitLab connector 沒有連線：稍後再試，或以 uran status 確認"],
      [webChatsRs, '"{name} is already running {open} task(s) (agents.{name}.parallel = {max}); wait for one to finish"', "dev is already running 2 task(s) (agents.dev.parallel = 2); wait for one to finish", "dev 正在執行 2 個任務 (同時最多 2 個)：等其中一個結束再開始"],
      [webChatsRs, '"at most {} open chats; close some first"', "at most 200 open chats; close some first", "開啟的對話已達上限 (200 段)：先封存一些"],
      [chatsRs, '"there are already {MAX_OPEN} open chats; close some first"', "there are already 200 open chats; close some first", "開啟的對話已達上限 (200 段)：先封存一些"],
      [chatsRs, '"there are already {MAX_OPEN} open chats; archive some first"', "there are already 200 open chats; archive some first", "開啟的對話已達上限 (200 段)：先封存一些"],
      [webChatsRs, '"chat {} runs in Environment {}, but {} now uses {now}; start a new chat"', "chat 1a-2b runs in Environment default, but dev now uses web; start a new chat", "這段對話在 Environment default，但 dev 已改用 web：請開一段新對話"],
      [chatRs, '"the permission prompt was already answered or expired"', "the permission prompt was already answered or expired", "這個權限詢問已回答過或已過期"],
      [webChatsRs, '"the message has already been sent or canceled"', "the message has already been sent or canceled", "這則訊息已送出或已取消"],
      [chatReplyRs, '"replying to a message is turned off (web.reply)"', "replying to a message is turned off (web.reply)", "「回覆訊息」已關閉"],
      [chatReplyRs, '"messages of a lobby chat cannot be replied to"', "messages of a lobby chat cannot be replied to", "大廳的對話不能回覆某一則"],
      [chatReplyRs, '"the message you are replying to is no longer in this chat"', "the message you are replying to is no longer in this chat", "找不到要回覆的訊息，可能已刪除"],
      [chatReplyRs, '"only messages can be replied to"', "only messages can be replied to", "只能回覆訊息"],
      [webRs, '"the core daemon is busy; try again"', "the core daemon is busy; try again", "core daemon 忙碌中，請再試一次"],
    ];
    for (const [src, literal, sent, text] of cases) {
      expect(src, literal).toContain(literal);
      expect(errorText(sent), sent).toBe(text);
    }
    expect(errorText("task 5 is assigned to dev now")).toBeNull();
    expect(errorText("the package x is not in the allowlist")).toBeNull();
  });

  it("排程：core 的原因、錯誤與通知", () => {
    for (const s of ["the turn failed; open the chat to see why", "its agent does not exist", "its cron expression is not valid", "{late} minutes late", "a run was skipped because the previous one was still going", "a run was skipped because the previous one still waits for an approval", "was paused: {why}", "cron never matches a date", "it is not active", "it is already active", "enable it first", "its chat waits for an approval; the wake starts after it is decided", "agent {} does not exist; edit it first", "schedule {} changed meanwhile; try again", "schedule {id} does not exist", "the host time zone cannot be read (date +%z), so schedules cannot be timed", "was paused after {} failures in a row: {why}"]) {
      expect(withoutTests(schedulesCmdRs), s).toContain(s);
    }
    expect(withoutTests(schedulesRs)).toContain("there are already {MAX_RECURRING} schedules; remove some first");
    expect(scheduleNote("reached web.watch_wakes_per_day; the changes are sent when the limit allows")).toBe("已達每日喚醒上限，有空位時一起送出");
    expect(scheduleNote("all its merge requests are merged or closed")).toBe("盯的 MR 都合併或關閉了");
    expect(noticeText("main proposed watch 3: reviewer alice", "schedule")).toBe("main 想盯 MR (reviewer alice)：到「排程」頁啟用");
    expect(noticeText("main added watch 3: g/p!1", "schedule")).toBe("main 開始盯 MR (g/p!1)");
    expect(withoutTests(watchesRs)).toContain("all its merge requests are merged or closed");
    expect(withoutTests(watchesRs)).toContain('the pipeline of {} failed {now} times in a row, so it no longer wakes the chat');
    expect(noticeText('schedule 3 "修 CI": the pipeline of g/p!1 failed 4 times in a row, so it no longer wakes the chat', "schedule")).toBe("「修 CI」：g/p!1 的 pipeline 連續失敗 4 次，先不再喚醒。到對話回覆後重新計算");
    expect(withoutTests(schedulesCmdRs)).toContain("a watch only starts when a merge request changes");
    for (const s of ["reached web.watch_wakes_per_day; the changes are sent when the limit allows"]) expect(withoutTests(threadsRs), s).toContain(s);
    expect(scheduleNote("75 minutes late")).toBe("晚了 75 分鐘");
    expect(scheduleNote("no engine")).toBe("no engine");
    expect(noticeText('schedule 3 "晨間 "整理"" was paused after 3 failures in a row: its agent does not exist')).toBe("排程「晨間 \"整理\"」連續失敗 3 次，已暫停：Agent 不存在：換一個 Agent 再啟用");
    expect(withoutTests(threadsRs)).toContain('the wake \\"{}\\" could not start and was dropped: {why}');
    expect(noticeText('修登入: the wake "看 CI" could not start and was dropped: no engine')).toBe("修登入：喚醒「看 CI」無法開始，已取消：no engine");
    expect(noticeText('the wake "看 CI" could not start and was dropped: no engine')).toBe("喚醒「看 CI」無法開始，已取消：no engine");
    expect(withoutTests(schedulesCmdRs)).toContain('{agent} {what} {id} \\"{title}\\" ({})');
    expect(noticeText('dev proposed schedule 3 "晨間" (0 9 * * *)')).toBe("dev 想新增排程「晨間」(0 9 * * *)：到「排程」頁啟用");
    expect(noticeText('dev added schedule 3 "晨間" (0 9 * * *)')).toBe("dev 新增了排程「晨間」(0 9 * * *)");
    const format = /"(must be 5 fields: [^"]+)"/.exec(protoSchedulesRs)![1]!;
    expect(errorText(format)).toContain("格式或範圍不對");
    expect(noticeText('schedule 3 "晨間" was paused: its agent does not exist')).toBe("排程「晨間」已暫停：Agent 不存在：換一個 Agent 再啟用");
    for (const e of ["cron never matches a date", "schedule 3: cron never matches a date", "the host time zone cannot be read (date +%z), so schedules cannot be timed", "there are already 30 schedules; remove some first", "schedule 3 does not exist", "schedule 3: enable it first", "schedule 3: its chat waits for an approval; the wake starts after it is decided", "schedule 3: it is not active", "schedule 3: it is already active", "schedule 3: agent dev does not exist; edit it first", "agent dev does not exist", "schedule 3 changed meanwhile; try again"]) {
      expect(errorText(e), e).toMatch(/[一-龥]/);
    }
  });

  it("服務的短用途", () => {
    expect(serviceInfo("portia")?.role).toBe("套件 proxy");
    expect(serviceInfo("agent-env-web")?.role).toBe("Agent");
    expect(serviceInfo("agent-env-")).toBeNull();
    expect(serviceInfo("hasOwnProperty")).toBeNull();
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
  it("送出的文字含設定的秘密或讀不到秘密：說明原因，不能確認略過", () => {
    expect(webReviewRs).toContain("contains a uran secret; remove it first");
    expect(errorText("the description contains a uran secret; remove it first")).toBe("描述含 uran 設定的秘密，沒有送出：先移除 (不能以確認略過)");
    expect(errorText("the reply contains a uran secret; remove it first")).toMatch(/^回覆含/);
    expect(webReviewRs).toContain("a configured secret cannot be checked, so text that looks like a key is not sent; ");
    expect(errorText("a configured secret cannot be checked, so text that looks like a key is not sent; fix it with `uran secret set <name>`")).toContain("有設定的秘密讀不到");
  });

  it("oberon 的前綴剝掉後照樣翻譯", () => {
    expect(errorText("oberon: conflict: changed on GitLab since it was opened; reload")).toMatch(/^GitLab 上已有更新/);
    expect(errorText("oberon: something else")).toBeNull();
  });

  it("讀不到 job、不能重新執行時說明缺的權限；其他狀態碼照原文", () => {
    expect(errorText("GET /projects/7/pipelines/50/jobs?per_page=100: HTTP 403")).toContain("Pipeline 讀取權限");
    expect(errorText("oberon: POST /projects/7/pipelines/50/retry: HTTP 403")).toContain("Pipeline 更新權限");
    expect(errorText("GET /projects/7/pipelines/50/jobs?per_page=100: HTTP 404")).toBeNull();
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
