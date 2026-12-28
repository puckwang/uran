import { describe, expect, it } from "vitest";
import type { PendingItem } from "../src/api/types";
import { topNotices } from "../src/lib/notices";
import { alertKey, allAlerts, canSkip, DISMISS_MS, isDismissed, parseDismissed, pendingText, setDismissed, type AlertSource, noticesShown } from "../src/lib/alerts";

const base = (over: Partial<AlertSource> = {}): AlertSource => ({ pending: [], outdated: 0, quota: null, ...over });
const now = Date.parse("2026-12-08T03:00:00Z");

describe("待辦", () => {
  it("誘餌列出被停的 Agent；容器待重建；配額 80% 以上；image 過舊的 key 只用種類", () => {
    const a = allAlerts(
      base({
        decoys: [{ environment: "web", path: "/opt/.env", events: ["open"], at: "2026-12-08T02:00:00Z" }],
        agents: [{ name: "main", environment: "web" }],
        outdated: 2,
        quota: { agent: null, five_hour: { used: 81, resets_at: 1_800_000_123 }, seven_day: { used: 79, resets_at: 1 }, updated: null },
        pending: [{ kind: "decoy", count: 1 }, { kind: "image_stale", count: 9, at_ms: null }],
      }),
      now,
    );
    expect(a.map((x) => x.key)).toEqual(["decoy:web:2026-12-08T02:00:00Z", "outdated:2", "quota:5 小時:500000", "image_stale"]);
    expect(a[0]!.text).toContain("已停止 main");
    expect(a[0]!.tone).toBe("bad");
    expect(a[0]!.ack).toBe("web");
  });

  it("總覽資料還沒讀：誘餌檔以數量顯示 (紅，不能解除)；鎖檔讀不到時另一筆", () => {
    const a = allAlerts(base({ pending: [{ kind: "decoy", count: 2, at_ms: 5 }] }), now);
    expect(a).toEqual([{ key: "decoy", tone: "bad", at: new Date(5), text: "2 個環境因誘餌檔被碰到而停止", go: { label: "查看", to: "#/audit/host?q=decoy" } }]);
    expect(allAlerts(base({ decoys: null }), now).map((x) => [x.key, x.tone])).toEqual([["decoy:unreadable", "bad"]]);
    expect(allAlerts(base({ pending: [{ kind: "decoy", count: 0 }] }), now)).toEqual([]);
  });

  it("需要 uran start：沒有按鈕 (要在終端機執行)", () => {
    const [a] = allAlerts(base({ pending: [{ kind: "start_needed", count: 1 }] }), now);
    expect(a).toMatchObject({ key: "start_needed:1", tone: "warn", text: "有設定還沒套用", go: { label: "套用", to: "#/system" } });
    expect(pendingText({ kind: "start_needed", count: 1 }).to).toBe("#/system");
    expect(pendingText({ kind: "uran_restart", count: 1 })).toEqual({ text: "uran 已更新：重啟後才會換成新版", to: "#/system" });
  });

  it("agent 的提問：連到最早的提問所屬的任務；沒有或不合法的任務 id 時到任務清單", () => {
    const [a] = allAlerts(base({ pending: [{ kind: "questions", count: 2, at_ms: 7, task_id: 41 }] }), now);
    expect(a).toEqual({ key: "questions:2:41:7", tone: "warn", at: new Date(7), text: "Agent 有 2 個提問等待回答", go: { label: "回答", to: "#/tasks?id=41" }, kind: "ask" });
    expect(pendingText({ kind: "questions", count: 1, task_id: 3 })).toEqual({ text: "Agent 有 1 個提問等待回答", to: "#/tasks?id=3" });
    for (const bad of [undefined, 0, -1, 1.5, Number.NaN, 2 ** 60, "5" as unknown as number]) {
      expect(pendingText({ kind: "questions", count: 1, task_id: bad }).to).toBe("#/tasks");
    }
    expect(allAlerts(base({ pending: [{ kind: "questions", count: 0, task_id: 1 }] }), now)).toEqual([]);
  });

  it("MR 上待送出的 draft note：連到最早的 draft 所屬的任務 (可略過)；沒有任務 id 時到任務清單", () => {
    const [a] = allAlerts(base({ pending: [{ kind: "drafts", count: 3, at_ms: 5, task_id: 12 }] }), now);
    expect(a).toEqual({ key: "drafts:3:12:5", tone: "warn", at: new Date(5), text: "MR 上有 3 則 bot 的 draft note 待送出", go: { label: "查看", to: "#/tasks?id=12" }, kind: "review" });
    expect(pendingText({ kind: "drafts", count: 1 }).to).toBe("#/tasks");
    expect(pendingText({ kind: "drafts", count: 1, task_id: -3 }).to).toBe("#/tasks");
    expect(allAlerts(base({ pending: [{ kind: "drafts", count: 0, task_id: 1 }] }), now)).toEqual([]);
  });

  it("等待回答的權限詢問：「回答」到對話頁", () => {
    const [a] = allAlerts(base({ pending: [{ kind: "chat_permit", count: 2, at_ms: 9 }] }), now);
    expect(a).toEqual({ key: "chat_permit:2:9", tone: "warn", at: new Date(9), text: "2 個權限詢問等待回答", go: { label: "回答", to: "#/chats" }, sticky: true, kind: "review" });
    // 權限詢問不能略過 (10 分鐘就逾時)
    expect(canSkip(a!)).toBe(false);
    expect(allAlerts(base({ pending: [{ kind: "chat_permit", count: 0 }] }), now)).toEqual([]);
  });

  it("配額的重置時間已過 (agent 沒有再回報)：視為未知，不列", () => {
    const nowS = Math.floor(now / 1000);
    const q = (resets_at: number) => ({ agent: null, five_hour: { used: 95, resets_at }, seven_day: null, updated: null });
    expect(allAlerts(base({ quota: q(nowS) }), now)).toEqual([]);
    expect(allAlerts(base({ quota: q(nowS - 3600) }), now)).toEqual([]);
    expect(allAlerts(base({ quota: q(nowS + 1) }), now).map((x) => x.text)).toEqual(["訂閱配額5 小時已用 95%，1 分後重置"]);
  });

  it("略過 24 小時後再出現；還原", () => {
    const d = setDismissed({}, "image_stale", 1000);
    expect(isDismissed(d, "image_stale", 1000 + DISMISS_MS - 1)).toBe(true);
    expect(isDismissed(d, "image_stale", 1000 + DISMISS_MS)).toBe(false);
    expect(isDismissed(d, "other", 1000)).toBe(false);
    expect(setDismissed(d, "image_stale", null)).toEqual({});
  });

  it("存的略過項目：只留 24 小時內、時間合理的，最多 100 筆", () => {
    const t = 10 * DISMISS_MS;
    expect(parseDismissed(JSON.stringify({ a: t - 1, b: t - DISMISS_MS, c: t + 1, d: "x", e: null, ["k".repeat(201)]: t }), t)).toEqual({ a: t - 1 });
    for (const raw of [null, "[]", "1", "{", " ".repeat(20_001)]) expect(parseDismissed(raw, t)).toEqual({});
    const many = Object.fromEntries(Array.from({ length: 120 }, (_, i) => [`k${i}`, t - i]));
    const kept = parseDismissed(JSON.stringify(many), t);
    expect(Object.keys(kept)).toHaveLength(100);
    expect(kept.k0).toBe(t);
    expect(kept.k119).toBeUndefined();
  });
});

describe("條款風險 (鈴鐺)", () => {
  const view = (level: "none" | "single" | "blocked" | "key_missing", message: string | null) => ({ auth: "oauth" as const, level, people: [], environments: [], message });
  it("A、D 為紅色 (不能略過)；A 附前往設定與條款說明；C、none 不列", () => {
    const a = allAlerts(base({ terms: view("blocked", "已停止處理 GitLab 任務：…") }), now);
    expect(a).toHaveLength(1);
    expect(a[0]).toMatchObject({ key: "terms:blocked", tone: "bad", go: { label: "前往設定", to: "#/settings/queue" }, link: { href: "https://code.claude.com/docs/en/legal-and-compliance" } });
    const d = allAlerts(base({ terms: view("key_missing", "已停止處理 GitLab 任務：Environment default 尚未載入 API key，請重建容器。") }), now);
    expect(d[0]).toMatchObject({ key: "terms:key_missing", tone: "bad" });
    expect(d[0]!.link).toBeUndefined();
    expect(allAlerts(base({ terms: view("single", "使用 Claude 訂閱 (OAuth)") }), now)).toEqual([]);
    expect(allAlerts(base({ terms: view("none", null) }), now)).toEqual([]);
    expect(allAlerts(base({ terms: view("blocked", null) }), now)).toEqual([]);
  });
});

describe("設定遷移 (鈴鐺)", () => {
  it("在待辦直接套用 (沒有連結)，不能略過；其他提醒照常可略過", () => {
    const a = allAlerts({ pending: [{ kind: "migration", count: 1 }, { kind: "proposals", count: 1 }], outdated: 0, quota: null });
    const m = a.find((x) => x.text === "設定遷移等你套用")!;
    expect(m).toMatchObject({ tone: "warn", go: null, migrate: true, sticky: true });
    expect(canSkip(m)).toBe(false);
    expect(canSkip(a.find((x) => x.key.startsWith("proposals"))!)).toBe(true);
    // 數量為 0：沒有這一項
    expect(allAlerts({ pending: [{ kind: "migration", count: 0 }], outdated: 0, quota: null })).toEqual([]);
  });
});

describe("略過的 key 含項目", () => {
  it("同樣的數量、不同的最早一項：key 不同 (略過舊的不會蓋掉新的)", () => {
    expect(alertKey({ kind: "questions", count: 1, at_ms: 100, task_id: 3 })).toBe("questions:1:3:100");
    expect(alertKey({ kind: "questions", count: 1, at_ms: 200, task_id: 4 })).toBe("questions:1:4:200");
    expect(alertKey({ kind: "proposals", count: 2 })).toBe("proposals:2");
    expect(alertKey({ kind: "proposals", count: 2, at_ms: null })).toBe("proposals:2");
    expect(alertKey({ kind: "image_stale", count: 9, at_ms: 5 })).toBe("image_stale");
  });

  it("有新版：略過的是這一版，更新的版本 (第一次看到的時間不同) 再通知", () => {
    for (const kind of ["claude_code_update", "uran_update"]) {
      expect(alertKey({ kind, count: 1, at_ms: 100 })).not.toBe(alertKey({ kind, count: 1, at_ms: 200 }));
      expect(pendingText({ kind, count: 1 }).to).toBe("#/settings/version");
      expect(pendingText({ kind, count: 1 }).text).toContain("有新版本");
    }
  });

  it("image 過舊的按鈕是「查看」(WebUI 不能重建)", () => {
    expect(pendingText({ kind: "image_stale", count: 9 }).to).toBe("#/settings/version");
  });
});

describe("要注意的通知", () => {
  const p = (count: number, at_ms: number): PendingItem => ({ kind: "notices", count, at_ms });
  it("列在鈴鐺並連到核准頁；舊的過期、數量變少時不算新的一項", () => {
    const [a] = allAlerts({ pending: [p(2, 1000)], outdated: 0, quota: null });
    expect(a).toMatchObject({ key: "notices:1000", tone: "warn", text: "2 則通知要注意 (push 含秘密、Agent 改了自己的設定等)", go: { label: "查看", to: "#/approvals?show=notice" } });
    expect(alertKey(p(1, 1000))).toBe(alertKey(p(2, 1000)));
    expect(alertKey(p(2, 2000))).not.toBe(alertKey(p(2, 1000)));
  });
  it("這一種還沒讀的都看過才算；其他種類與收合的不算", () => {
    const n = (ms: number, kind = "secret_pushed") => ({ created: new Date(ms).toISOString(), kind });
    const all = () => true;
    expect(noticesShown([p(1, 1000)], [n(1000)], all)).toBe("notices:1000");
    expect(noticesShown([p(1, 1000)], [n(999)], all)).toBeNull();
    // 同一時間的其他種類不算
    expect(noticesShown([p(1, 1000)], [n(1000, "action")], all)).toBeNull();
    expect(noticesShown([p(1, 1000)], null, all)).toBeNull();
    // 兩則沒讀，較舊的收合：還沒看完；再舊的 (已讀) 收合無妨
    const rows = [n(3000, "agent"), n(1000), n(900), n(800)];
    expect(noticesShown([p(2, 1000)], rows, (x) => x !== rows[2])).toBeNull();
    expect(noticesShown([p(2, 1000)], rows, (x) => x !== rows[3])).toBe("notices:1000");
    // 編號與時間的順序不同
    expect(noticesShown([p(2, 1000)], [n(999), n(1000)], all)).toBe("notices:1000");
    // Agent 的通知另計：兩種各看各的
    const own: PendingItem = { kind: "agent_notices", count: 1, at_ms: 3000 };
    expect(noticesShown([own], rows, all)).toBeNull();
    expect(noticesShown([p(1, 9000), own], rows, all, "agent_notices")).toBe("agent_notices:3000");
    expect(noticesShown([own], rows, (x) => x !== rows[0], "agent_notices")).toBeNull();
    expect(noticesShown([], rows, all)).toBeNull();
    expect(noticesShown(null, rows, all)).toBeNull();
  });

  it("收合的通知：Agent 能觸發的 (notify_user、tune_self) 再多也不會擠掉警告", () => {
    const secret = { kind: "secret_pushed" };
    const spam = Array.from({ length: 20 }, (_, i) => ({ kind: i % 2 ? "tuned" : "agent" }));
    const top = topNotices([...spam, secret]);
    expect(top.has(secret)).toBe(true);
    expect(top.size).toBe(4);
    expect(topNotices(Array.from({ length: 9 }, () => ({ kind: "action" }))).size).toBe(8);
  });
});
