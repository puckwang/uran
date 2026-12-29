//! 工作中阻止 macOS 閒置休眠 (`agent.prevent_sleep`)：Agent 工作時以 `caffeinate -i` 持有電源 assertion，結束後放開。
//! 只阻止閒置造成的休眠：螢幕照常關閉，闔上筆電、使用者自己選休眠時照常休眠。其他系統不做任何事。

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::agent::{LiveSession, SessionKind};
use super::{Context, agent, chat, services};
use crate::config::Config;
use crate::error::Result;
use crate::tasks::Store;
use crate::{home, sanitize, time, transcript};

/// 以絕對路徑執行，不經 PATH
const CAFFEINATE: &str = "/usr/bin/caffeinate";
/// 多久檢查一次
const TICK: Duration = Duration::from_secs(10);
/// 沒有工作後多久才放開：涵蓋回合之間的空檔 (接續的 Thread、主對話的喚醒)
const LINGER: Duration = Duration::from_secs(120);
/// `uran agent` 的互動 session 最近多久內有動作才算工作中：終端機可能開著沒人用。
/// tool 執行期間沒有新的動作，所以要比最久的 tool 長 (`runtime/compose.yml` 的 `MCP_TOOL_TIMEOUT`，1300 秒)
const ACTIVE: Duration = Duration::from_secs(30 * 60);

/// 持有 assertion 的 `caffeinate`
struct Holder {
    program: &'static str,
    child: Option<Child>,
    /// 最後一次看到有工作
    busy: Option<Instant>,
    /// 啟動不了或自己結束了：已記過 log，放開之前不再記
    failed: bool,
}

impl Holder {
    fn new(program: &'static str) -> Self {
        Self {
            program,
            child: None,
            busy: None,
            failed: false,
        }
    }

    /// `enabled`：設定；`working`：現在有工作。設定關閉時立即放開
    fn update(&mut self, enabled: bool, working: bool, now: Instant) {
        if working {
            self.busy = Some(now);
        }
        let recent = self.busy.is_some_and(|t| now.saturating_duration_since(t) < LINGER);
        if enabled && recent {
            self.hold();
        } else {
            self.release();
        }
    }

    fn hold(&mut self) {
        if let Some(c) = &mut self.child {
            match c.try_wait() {
                Ok(None) => return,
                // 自己結束或被別人結束：重新啟動
                end => {
                    self.child = None;
                    if !self.failed {
                        let why = end.map_or_else(|e| e.to_string(), |s| s.map_or_else(String::new, |s| s.to_string()));
                        dlog!("sleep: {} ended ({why}); starting it again", self.program);
                    }
                    self.failed = true;
                }
            }
        }
        // -w：daemon 結束 (含當機、kill -9) 時 caffeinate 也結束，不會一直不休眠
        let res = Command::new(self.program)
            .args(["-i", "-w", &std::process::id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match res {
            Ok(c) => {
                self.child = Some(c);
                if !self.failed {
                    dlog!("sleep: kept awake while agents work (agent.prevent_sleep)");
                }
            }
            Err(e) => {
                if !self.failed {
                    dlog!("sleep: cannot run {}: {e}", self.program);
                }
                self.failed = true;
            }
        }
    }

    fn release(&mut self) {
        self.failed = false;
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
            dlog!("sleep: allowed again");
        }
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        self.release();
    }
}

/// daemon 的 thread：每 [`TICK`] 檢查一次 (每次重讀設定，不需要重啟 daemon)
pub fn watch_loop(ctx: &Context) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let mut holder = Holder::new(CAFFEINATE);
    let mut enabled = ctx.cfg.agent.prevent_sleep;
    let mut last_error = String::new();
    loop {
        let mut error = String::new();
        // 讀不到 (例如手動改壞) 時沿用上一次的值：工作到一半不放開
        match Config::load_readonly(&ctx.home) {
            Ok(c) => enabled = c.agent.prevent_sleep,
            Err(e) => error = e.0,
        }
        let working = enabled
            && working(ctx).unwrap_or_else(|e| {
                error = e.0;
                false
            });
        // 同一個錯誤持續時只記一次，恢復後再發生時再記
        if error != last_error && !error.is_empty() {
            dlog!("sleep: {}", sanitize::terminal_safe(&error));
        }
        last_error = error;
        holder.update(enabled, working, Instant::now());
        std::thread::sleep(TICK);
    }
}

/// 有 Agent 在工作：回合進行中 (等使用者回答權限詢問時也算，沒有回答時 [`chat::PERMIT_MS`] 後自己繼續)、
/// 回合的容器正在啟動、遠端控制開著 (休眠後手機連不上)，或 [`any_session_working`]
fn working(ctx: &Context) -> Result<bool> {
    Ok(chat::any_running()
        || services::preparing()
        || super::remote::any_on()
        || super::console::on()
        || any_session_working(ctx)?)
}

/// 有 [`session_working`] 的 session
fn any_session_working(ctx: &Context) -> Result<bool> {
    let sessions = agent::live_session_list(&ctx.path(home::STATE));
    if sessions.is_empty() {
        return Ok(false);
    }
    let store = Store::open(&ctx.home)?;
    let since = time::now_ms() - ACTIVE.as_millis() as i64;
    let claude = agent::agent_claude_path(&ctx.home);
    // hook 在 tool 與回合結束時回報 (含 subagent 的)；session 紀錄在收到 prompt、開始 tool 時寫入。
    // 同一個 Agent 的對話與任務也寫在那個目錄 (檔名是對話的 id)：不算這個終端機的
    let turn = |id: &str| store.chat(id).is_ok_and(|c| c.is_some());
    let active = |s: &LiveSession| {
        Ok(store.usage_reported_since(&s.id, since)? || transcript::written_within(&claude, &s.agent, ACTIVE, turn))
    };
    for s in &sessions {
        if session_working(s, active)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// session 紀錄是否算工作中：
/// - 互動 session：最近有動作 (`active`)
/// - 對話與任務的回合：不看紀錄。都由這個 daemon 執行 ([`chat::any_running`])，紀錄可能是當機後殘留、pid 被重用的
/// - 其他種類：執行期間都算
fn session_working(s: &LiveSession, active: impl Fn(&LiveSession) -> Result<bool>) -> Result<bool> {
    match s.kind {
        k if k == SessionKind::Agent.as_str() => active(s),
        k if k == SessionKind::Chat.as_str() || k == SessionKind::Auto.as_str() => Ok(false),
        _ => Ok(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(kind: SessionKind) -> LiveSession {
        let label = agent::session_label(kind, "main", "0123456789abcdef", "default", None);
        agent::parse_session(1, &label).unwrap()
    }

    #[test]
    fn an_open_terminal_counts_only_while_it_is_active() {
        let s = session(SessionKind::Agent);
        assert!(session_working(&s, |_| Ok(true)).unwrap());
        assert!(!session_working(&s, |_| Ok(false)).unwrap());
    }

    /// 回合以 daemon 自己的狀態判斷：當機後殘留的紀錄 (pid 被重用) 不會一直不休眠
    #[test]
    fn leftover_turn_records_do_not_count() {
        for kind in [SessionKind::Chat, SessionKind::Auto] {
            assert!(!session_working(&session(kind), |_| Ok(true)).unwrap());
        }
        // 開著就算的種類 (例如遠端控制)
        let mut other = session(SessionKind::Agent);
        other.kind = "remote";
        assert!(session_working(&other, |_| Ok(false)).unwrap());
    }

    /// 從 session 紀錄、Claude Code 的 session 紀錄與用量表一路接到結果
    #[test]
    fn terminals_are_found_from_the_records_on_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let home = home::Home::open_at(&tmp.path().join("u")).unwrap();
        let ctx = Context::for_test(home, Config::default());
        let id = "0123456789abcdef";
        let label = agent::session_label(SessionKind::Agent, "main", id, "default", None);
        let working = || any_session_working(&ctx).unwrap();
        assert!(!working(), "no session");
        let record = agent::Session::record(&ctx.path(home::STATE), std::process::id(), &label).unwrap();
        assert!(!working(), "an idle terminal");

        // 同一個 Agent 的 WebUI 對話寫的紀錄不算，終端機自己的才算
        let store = Store::open(&ctx.home).unwrap();
        let chat = "11111111-2222-4333-8444-555555555555";
        store.chat_create(chat, "main", "default", "web", None, "t").unwrap();
        let dir = agent::agent_claude_path(&ctx.home).join("projects/-workspace-main");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{chat}.jsonl")), "").unwrap();
        assert!(!working(), "a chat of the same agent");
        let own = dir.join("99999999-2222-4333-8444-555555555555.jsonl");
        std::fs::write(&own, "").unwrap();
        assert!(working(), "the terminal wrote its transcript");
        std::fs::remove_file(&own).unwrap();
        assert!(!working());

        // hook 的回報
        let ev = crate::tasks::UsageEvent {
            kind: "tool".into(),
            tool: Some("Bash".into()),
            ..Default::default()
        };
        store.usage_add("main", id, &ev).unwrap();
        assert!(working(), "a hook reported");
        std::fs::remove_file(record).unwrap();
        assert!(!working(), "the terminal was closed");
    }

    /// 互動 session 的 tool 執行期間沒有動作：窗口要比 agent 容器中最久的 tool 長
    #[test]
    fn the_window_is_longer_than_the_longest_tool() {
        let compose = include_str!("../../../runtime/compose.yml");
        // 遙控台的 wait_for_updates 等一整天，不是 agent 的
        let console = compose
            .split_once("\n  console:\n")
            .unwrap()
            .1
            .split_once("\n  egress-console:\n")
            .unwrap()
            .0;
        let ms: i64 = compose
            .replace(console, "")
            .lines()
            .find_map(|l| l.trim().strip_prefix("MCP_TOOL_TIMEOUT: \"")?.split('"').next())
            .unwrap()
            .parse()
            .unwrap();
        assert!(ACTIVE.as_millis() as i64 > ms);
    }

    /// 假的 caffeinate：記下參數後一直執行，直到被結束
    fn fake(dir: &std::path::Path) -> &'static str {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("caffeinate");
        std::fs::write(
            &p,
            format!("#!/bin/sh\necho \"$@\" >>{}/args\nexec sleep 60\n", dir.display()),
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        Box::leak(p.display().to_string().into_boxed_str())
    }

    /// 剛寫好的腳本在平行測試中可能暫時不能執行 (ETXTBSY)：同 daemon，下一次檢查再試
    fn held(h: &mut Holder, now: Instant) -> u32 {
        for _ in 0..100 {
            h.update(true, true, now);
            if let Some(c) = &h.child {
                return c.id();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("caffeinate did not start");
    }

    #[test]
    fn holds_while_working_and_releases_after_the_linger() {
        let tmp = tempfile::tempdir().unwrap();
        let mut h = Holder::new(fake(tmp.path()));
        let t = Instant::now();
        let pid = |h: &Holder| h.child.as_ref().map(Child::id);
        h.update(true, false, t);
        assert_eq!(pid(&h), None, "nothing is running");
        let first = held(&mut h, t);
        // 回合之間的空檔沿用同一個程序；到時間才放開
        h.update(true, false, t + LINGER - Duration::from_secs(1));
        assert_eq!(pid(&h), Some(first));
        h.update(true, false, t + LINGER);
        assert_eq!(pid(&h), None);
        assert!(!crate::lock::alive(first), "caffeinate was stopped");
        // 關閉設定時立即放開
        let second = held(&mut h, t);
        // 等假程式寫完參數再放開 (macOS 第一次執行新的腳本可能較慢)
        let want = format!("-i -w {}\n", std::process::id());
        let args = || std::fs::read_to_string(tmp.path().join("args")).unwrap_or_default();
        for _ in 0..3000 {
            if args().ends_with(&want) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(args().ends_with(&want), "{:?}", args());
        h.update(false, true, t);
        assert_eq!(pid(&h), None);
        assert!(!crate::lock::alive(second));
    }

    #[test]
    fn restarts_when_killed_and_survives_a_missing_program() {
        let tmp = tempfile::tempdir().unwrap();
        let mut h = Holder::new(fake(tmp.path()));
        let t = Instant::now();
        let first = held(&mut h, t);
        let c = h.child.as_mut().unwrap();
        c.kill().unwrap();
        c.wait().unwrap();
        assert_ne!(held(&mut h, t), first);
        assert!(h.failed, "logged once until it is released");
        h.update(false, true, t);
        assert!(!h.failed);

        let mut none = Holder::new("/nonexistent-uran-test");
        none.update(true, true, t);
        assert!(none.child.is_none() && none.failed);
    }

    /// 真的 caffeinate：接受這組參數、持續執行 (Release 的 macOS runner 會跑)
    #[cfg(target_os = "macos")]
    #[test]
    fn the_real_caffeinate_accepts_the_arguments() {
        let mut h = Holder::new(CAFFEINATE);
        h.update(true, true, Instant::now());
        std::thread::sleep(Duration::from_millis(500));
        assert!(h.child.as_mut().unwrap().try_wait().unwrap().is_none());
    }
}
