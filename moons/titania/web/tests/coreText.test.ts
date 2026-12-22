import { describe, expect, it } from "vitest";
import { errorText, maybeApplied, openTaskOf, isHostPortError, hostEventLabel, reasonText, runResultText, toolLabel } from "../src/lib/coreText";
import { formatNumber, withDays } from "../src/lib/format";
import { serviceRole } from "../src/lib/services";

describe("core 的代碼與訊息 → 中文", () => {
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

  it("停止原因：逾時、重啟、取消；未完成任務的後綴；不認得的照原文", () => {
    expect(reasonText("timed out after 15 minutes")).toBe("逾時 (15 分)");
    expect(reasonText("auto: timed out after 15 minutes without completing the task")).toBe("逾時 (15 分)，未完成任務");
    expect(reasonText("auto: the core daemon restarted without completing the task")).toBe("core daemon 重新啟動，未完成任務");
    expect(reasonText("auto: the task is no longer claimed by auto-1")).toBe("任務已不由 auto-1 處理");
    expect(reasonText("auto: could not start the agent: no image")).toBe("無法啟動 agent：no image");
    expect(reasonText("LGTM")).toBe("LGTM");
  });

  it("執行的結果：完成、失敗與原因 (第一行)", () => {
    expect(runResultText("done: LGTM")).toBe("完成：LGTM");
    expect(runResultText("done")).toBe("完成");
    expect(runResultText("failed: auto: stopped without completing the task\nmore")).toBe("失敗：Auto 已停止，未完成任務");
    expect(runResultText("auto: lost the agent process")).toBe("agent 的程序不見了");
    expect(runResultText("cancelled: auto: the task was cancelled")).toBe("已取消：任務已取消");
  });

  it("操作失敗的訊息：整句比對，欄位前綴保留；不認得的為 null", () => {
    expect(errorText("minutes: at most 480 minutes")).toBe("minutes：最多 480 分鐘");
    expect(errorText("too many requests; try again in a minute")).toBe("請求太頻繁，請稍後再試");
    expect(errorText("name: already exists")).toBe("name：已存在");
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
