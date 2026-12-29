// 清單的時間 (24 小時內相對時間)、核准類型的名稱與 icon、主機稽核的欄位名稱、轉送的等待原因、處理序列卡片的任務標題
import { describe, expect, it } from "vitest";
import type { AgentView, ApprovalView, AutoStatusView } from "../src/api/types";
import { actionIcon, actionLabel } from "../src/lib/approvals";
import { buildBoard } from "../src/lib/board";
import { ago, formatMs, relTime, RECENT_S } from "../src/lib/format";
import { forwardWait } from "../src/lib/forwards";
import { hostFields, kvLabel } from "../src/lib/labels";

// 本地時間 2026-12-10 15:00:00 (與時區無關)
const NOW = new Date(2026, 11, 10, 15, 0, 0).getTime();
const S = 1000;

describe("relTime", () => {
  it("24 小時內為相對時間，完整時間在 full", () => {
    expect(relTime(NOW, NOW)).toEqual({ text: "剛剛", full: "2026-12-10 15:00:00" });
    expect(relTime(NOW - 59 * S, NOW).text).toBe("剛剛");
    expect(relTime(NOW - 60 * S, NOW).text).toBe("1 分前");
    expect(relTime(NOW - 3599 * S, NOW).text).toBe("59 分前");
    expect(relTime(NOW - 3600 * S, NOW).text).toBe("1 小時前");
    expect(relTime(NOW - (RECENT_S - 1) * S, NOW)).toEqual({ text: "23 小時前", full: "2026-12-09 15:00:01" });
  });

  it("24 小時以上 (含剛好 24 小時) 為日期", () => {
    expect(relTime(NOW - RECENT_S * S, NOW)).toEqual({ text: "2026-12-09", full: "2026-12-09 15:00:00" });
    expect(relTime(new Date(2025, 0, 2, 3, 4, 5).getTime(), NOW)).toEqual({ text: "2025-01-02", full: "2025-01-02 03:04:05" });
  });

  it("未來的時間：1 分鐘內 (時鐘誤差) 為剛剛，更久為日期", () => {
    expect(relTime(NOW + 60 * S, NOW).text).toBe("剛剛");
    expect(relTime(NOW + 61 * S, NOW).text).toBe("2026-12-10");
  });

  it("ISO 字串與 epoch 毫秒相同；讀不出的照原文 (清洗)，空的為 —", () => {
    const iso = new Date(NOW - 5 * 60 * S).toISOString();
    expect(relTime(iso, NOW)).toEqual(relTime(NOW - 5 * 60 * S, NOW));
    expect(relTime(iso, NOW).text).toBe("5 分前");
    expect(relTime("yesterday\u202e", NOW)).toEqual({ text: "yesterday�", full: "yesterday�" });
    expect(relTime(null, NOW)).toEqual({ text: "—", full: "" });
    expect(relTime(undefined, NOW)).toEqual({ text: "—", full: "" });
    expect(relTime("", NOW)).toEqual({ text: "—", full: "" });
    expect(relTime(Number.NaN, NOW).text).toBe("NaN");
  });

  it("ago 與 formatMs 不變", () => {
    expect(ago(86_399)).toBe("23 小時前");
    expect(ago(86_400)).toBe("1 天前");
    expect(formatMs(NOW)).toBe("2026-12-10 15:00:00");
  });
});

describe("核准的類型", () => {
  it("core 的動作名稱都有中文與類型 icon", () => {
    const cases: [string, string, string][] = [
      ["push ci", "Push", "push"],
      ["approve", "核准 MR", "check"],
      ["related mrs", "相關 MR", "mr"],
      ["claim", "接手任務", "hand"],
      ["transfer", "轉移任務", "next"],
      ["read mr", "讀取範圍外的 MR", "mr"],
      ["review large MR", "審查大 MR", "mr"],
      ["package", "套件申請", "box"],
      ["forward", "轉送申請", "link"],
      ["auto untrusted", "不受信任的任務交給 Auto", "bot"],
      ["continue agent chain", "繼續任務鏈", "branch"],
      ["comment", "GitLab 留言", "chat"],
      ["reply", "回覆審查", "edit"],
      ["ask", "Agent 的提問", "chat"],
    ];
    for (const [a, label, icon] of cases) {
      expect(actionLabel(a), a).toBe(label);
      expect(actionIcon(a), a).toBe(icon);
    }
  });

  it("不認得的動作：名稱照原文，icon 用風險的 icon (位元組完全相等才算認得)", () => {
    expect(actionIcon("Push CI")).toBe("alert");
    expect(actionIcon("Comment")).toBe("info");
    expect(actionIcon("Something")).toBe("shield");
    expect(actionIcon("改 CI 的 push")).toBe("alert");
    expect(actionIcon("x", "FORCE PUSH main")).toBe("alert");
    expect(actionIcon("__proto__")).toBe("shield");
    expect(actionLabel("Review large MR")).toBe("Review large MR");
  });
});

describe("主機稽核的欄位", () => {
  it("認得的欄位名稱以中文顯示，其他為 null", () => {
    expect(kvLabel("actor")).toBe("操作者");
    expect(kvLabel("key")).toBe("設定鍵");
    expect(kvLabel("loosening")).toBe("放寬");
    expect(kvLabel("seq")).toBeNull();
    expect(kvLabel("Actor")).toBeNull();
    expect(kvLabel("toString")).toBeNull();
    expect(kvLabel("__proto__")).toBeNull();
  });

  it("hostFields：去掉來源欄已有的 via、source；格式不符時 null", () => {
    expect(hostFields("actor=uran source=uran via=web")).toEqual([["actor", "uran"]]);
    expect(hostFields("actor=uran via=console")).toEqual([["actor", "uran"], ["via", "console"]]);
    expect(hostFields("via=cli seq=1")).toEqual([["seq", "1"]]);
    expect(hostFields("via=web")).toEqual([]);
    expect(hostFields("via=web note=a b user=uran")).toEqual([["note", "a b"], ["user", "uran"]]);
    expect(hostFields("hello via=web")).toBeNull();
  });
});

describe("轉送的等待原因", () => {
  it("容器沒在執行時等容器，執行中時為 port 被占用", () => {
    expect(forwardWait(false).label).toBe("等待容器");
    expect(forwardWait(true).label).toBe("port 被占用");
    expect(forwardWait(true).why).toContain("每 30 秒重試");
    expect(forwardWait(false).why).toContain("每 30 秒重試");
    // core 回報的原因優先
    const used = forwardWait(false, "127.0.0.1:5173: Address already in use (os error 48)");
    expect(used.label).toBe("port 被占用");
    expect(used.why).toContain("5173");
    // HTTPS proxy 還沒好不是失敗
    expect(forwardWait(true, "starting")).toEqual({ label: "準備中", why: "正在啟動 HTTPS proxy" });
    expect(forwardWait(true, "building the HTTPS proxy (first use or after an update; this can take a few minutes)").why).toContain("可能要幾分鐘");
    expect(forwardWait(true, "cannot listen on 127.0.0.1 and [::1] port 1782 (Address already in use (os error 48)); free the port or change web.dev_port")).toEqual({
      label: "port 被占用",
      why: "主機的 port 1782 被其他程式占用：關掉它，或到「設定 → WebUI」換 HTTPS 轉送的 port；每 30 秒重試",
    });
    expect(forwardWait(true, "bad\u202e").label).toBe("開始失敗");
    expect(forwardWait(true, "bad\u202e").why).toContain("bad�");
  });
});

describe("處理序列：只有待核准的卡片", () => {
  const agent = (name: string, task_id: number | null, task_title: string | null): AgentView => ({
    name,
    state: "waiting",
    task_id,
    task_title,
    environment: "default",
    sessions: 1,
    stuck_task: null,
    configured: true,
  });
  const approval = (id: number, a: string, task_id: number): ApprovalView => ({
    id,
    action: "push ci",
    agent: a,
    task_id,
    summary: ".gitlab-ci.yml @@ -12,6 +12,9 @@",
    status: "pending",
    created: new Date(NOW - 60 * S).toISOString(),
    expires: new Date(NOW + 3600 * S).toISOString(),
  });
  const auto: AutoStatusView = { agents: [], turn_minutes: 300, gitlab_ready: true, waiting_total: 0, waiting: [], history: [], finished: [], today_done: 0, today_failed: 0 };

  it("任務標題由 Agent 目前的任務取得；不是同一個任務或沒有任務時為 null", () => {
    const b = buildBoard(auto, [agent("main", 12, "修正登入"), agent("rev", 99, "別的任務")], [approval(1, "main", 12), approval(2, "rev", 15), approval(3, "main", 0)], NOW);
    const byId = new Map(b.tickets.map((t) => [t.approvals[0]!.id, t]));
    expect([byId.get(1)!.taskId, byId.get(1)!.title]).toEqual([12, "修正登入"]);
    expect([byId.get(2)!.taskId, byId.get(2)!.title]).toEqual([15, null]);
    expect([byId.get(3)!.taskId, byId.get(3)!.title]).toEqual([null, null]);
  });

  it("其他 Agent 的同編號任務不算", () => {
    const b = buildBoard(auto, [agent("rev", 12, "rev 的任務")], [approval(1, "main", 12)], NOW);
    expect(b.tickets[0]!.title).toBeNull();
  });
});
