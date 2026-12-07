import { describe, expect, it } from "vitest";
import { allAlerts, alertsOf, type Shared } from "../src/pages/OverviewWidgets";
import { shade, compact, DEFAULT_OPTIONS, DEFAULTS, DISMISS_MS, defaultLayout, dismiss, dropItem, envService, failureRate, groupUsage, histogram, hostName, hostRows, logLevel, mergeLogs, isDismissed, moveItem, parseLayout, quotaLabel, repoState, setItem, systemPercents, stack, toneAt, waitedMinutes } from "../src/lib/dashboard";

const ids = (l: { items: { id: string }[] }) => l.items.map((x) => x.id);

describe("parseLayout", () => {
  it("沒有、壞掉、型別不對時用預設值", () => {
    for (const raw of [null, "", "x", "[]", "null", "1", '"a"', `{"items":${"[".repeat(5)}}`]) {
      expect(parseLayout(raw)).toEqual(defaultLayout());
    }
  });

  it("丟掉不認得與重複的 widget，少的補在最後；大小與隱藏不對時用該 widget 的預設值", () => {
    const l = parseLayout(
      JSON.stringify({
        items: [
          { id: "logs", size: 1, hide: true },
          { id: "__proto__", size: 4 },
          { id: "logs", size: 4 },
          { id: "queue", size: 3, hide: "yes" },
          "alerts",
        ],
      }),
    );
    expect(ids(l).slice(0, 2)).toEqual(["logs", "queue"]);
    expect(l.items[0]).toEqual({ id: "logs", size: 1, hide: true });
    expect(l.items[1]).toEqual({ id: "queue", size: 4, hide: false });
    expect(l.items).toHaveLength(DEFAULTS.length);
    expect(new Set(ids(l)).size).toBe(DEFAULTS.length);
  });

  it("範圍只收三種；略過的項目只留 24 小時內、時間合理的", () => {
    const now = 10 * DISMISS_MS;
    expect(parseLayout('{"range":"7d"}').range).toBe("7d");
    for (const r of ["7D", "30d", 1, null]) expect(parseLayout(JSON.stringify({ range: r })).range).toBe("1h");
    const l = parseLayout(JSON.stringify({ dismissed: { a: now - 1, b: now - DISMISS_MS, c: now + 1, d: "x", e: Number.NaN } }), now);
    expect(l.dismissed).toEqual({ a: now - 1 });
  });

  it("widget 的設定：整數且在範圍內才採用；門檻必須 warn < bad，否則兩個都用預設值", () => {
    expect(parseLayout("{}").opts).toEqual(DEFAULT_OPTIONS);
    expect(parseLayout(JSON.stringify({ opts: { warn: 60, bad: 90, overdueMin: 10, agentRows: 3, agentSort: "tools", agentDir: 1 } })).opts).toEqual({ warn: 60, bad: 90, overdueMin: 10, agentRows: 3, agentSort: "tools", agentDir: 1, waitMode: "mini", recentMode: "list" });
    // 警示門檻可到 100；Agent 列數 3–30；排序欄只收認得的
    expect(parseLayout(JSON.stringify({ opts: { warn: 99, bad: 100 } })).opts).toMatchObject({ warn: 99, bad: 100 });
    expect(parseLayout(JSON.stringify({ opts: { agentSort: "evil", agentDir: 2 } })).opts).toMatchObject({ agentSort: "run", agentDir: -1 });
    for (const opts of [{ warn: 90, bad: 80 }, { warn: 80, bad: 80 }, { warn: 90, bad: 101 }, { warn: 0, bad: 50 }]) {
      const o = parseLayout(JSON.stringify({ opts })).opts;
      expect([o.warn, o.bad], JSON.stringify(opts)).toEqual([DEFAULT_OPTIONS.warn, DEFAULT_OPTIONS.bad]);
    }
    // 只有一個不合格時，另一個仍採用 (與預設值比較後仍須 warn < bad)
    expect(parseLayout(JSON.stringify({ opts: { warn: 50, bad: 101 } })).opts.warn).toBe(50);
    expect(parseLayout(JSON.stringify({ opts: { warn: 60.5, bad: 90 } })).opts.bad).toBe(90);
    for (const opts of [{ overdueMin: 0 }, { overdueMin: 1441 }, { agentRows: 2 }, { agentRows: 31 }, { agentRows: null }, [], "x"]) {
      expect(parseLayout(JSON.stringify({ opts })).opts, JSON.stringify(opts)).toEqual(DEFAULT_OPTIONS);
    }
  });

  it("過大的值不解析", () => {
    expect(parseLayout(" ".repeat(20_001))).toEqual(defaultLayout());
  });
});

describe("版面操作", () => {
  it("上下移動只在顯示中的 widget 之間，隱藏的位置不變", () => {
    const l = setItem(defaultLayout(), "recent", { hide: true });
    const m = moveItem(l, "system", -1);
    // system 跳過隱藏的 recent，和 queue 交換
    expect(ids(m).slice(0, 4)).toEqual(["alerts", "system", "recent", "queue"]);
    expect(moveItem(l, "alerts", -1)).toBe(l);
    const last = l.items.filter((x) => !x.hide).at(-1)!.id;
    expect(moveItem(l, last, 1)).toBe(l);
  });

  it("拖拉：往後拖放在目標之後、往前拖放在目標之前", () => {
    const l = defaultLayout();
    expect(ids(dropItem(l, "alerts", "recent")).slice(0, 4)).toEqual(["queue", "recent", "alerts", "system"]);
    expect(ids(dropItem(l, "system", "queue")).slice(0, 4)).toEqual(["alerts", "system", "queue", "recent"]);
    expect(dropItem(l, "queue", "queue")).toBe(l);
  });

  it("略過 24 小時後再出現", () => {
    const l = dismiss(defaultLayout(), "decoy:web", 1000);
    expect(isDismissed(l, "decoy:web", 1000 + DISMISS_MS - 1)).toBe(true);
    expect(isDismissed(l, "decoy:web", 1000 + DISMISS_MS)).toBe(false);
    expect(isDismissed(l, "other", 1000)).toBe(false);
  });
});

describe("數值", () => {
  it("配額的重置時間", () => {
    expect(quotaLabel(null, 0)).toBeNull();
    expect(quotaLabel({ used: 1, resets_at: 100 }, 100)).toBe("已重置");
    expect(quotaLabel({ used: 1, resets_at: 160 }, 100)).toBe("1 分後重置");
    expect(quotaLabel({ used: 1, resets_at: 101 }, 100)).toBe("1 分後重置");
    expect(quotaLabel({ used: 1, resets_at: 100 + 3600 }, 100)).toBe("1 小時 0 分後重置");
    expect(quotaLabel({ used: 1, resets_at: 100 + 3 * 86400 + 2 * 3600 + 60 }, 100)).toBe("3 天 2 小時後重置");
  });

  it("失敗率", () => {
    expect(failureRate(0, 0)).toBeNull();
    expect(failureRate(4, 1)).toBe(20);
    expect(failureRate(2, 1)).toBe(33);
    expect(failureRate(0, 3)).toBe(100);
  });
});

describe("系統：堆疊長條與分組", () => {
  it("各段依比例排開；合計超過 total 時等比例縮到 100；負值當 0", () => {
    const parts = [
      { cls: "k-e0-a0", label: "a", value: 25 },
      { cls: "k-e0-self", label: "b", value: 50 },
    ];
    expect(stack(parts, 100).map((p) => [p.x, p.w])).toEqual([
      [0, 25],
      [25, 50],
    ]);
    // 合計 150 > total 100：25/150、50/150 → 16.67、33.33；總和不超過 100
    const over = stack([...parts, { cls: "k-uran", label: "c", value: 75 }], 100);
    expect(over.map((p) => Math.round(p.w * 100) / 100)).toEqual([16.67, 33.33, 50]);
    expect(over[2]!.x + over[2]!.w).toBeCloseTo(100, 6);
    expect(stack([{ cls: "k-sys", label: "x", value: -5 }], 10)[0]!.w).toBe(0);
    expect(stack(parts, 0).every((p) => p.w === 0)).toBe(true);
  });

  it("依 Environment 分組：容器本身 = 容器 − 各 Agent (不小於 0)，其他容器合計；停止的容器不算", () => {
    expect(envService("default")).toBe("agent");
    expect(envService("web")).toBe("agent-env-web");
    const c = (name: string, state: string, cpu: number, mem: number) => ({ name, state, cpu_x10: cpu, mem_used: mem, swap_used: null });
    const g = groupUsage(
      [c("agent", "running", 1000, 800), c("agent-env-web", "exited", 500, 500), c("portia", "running", 30, 70), c("egress", "running", 10, 30), c("db", "exited", 999, 999)],
      [
        { name: "main", cpu_x10: 600, mem: 300 },
        { name: "auto-1", cpu_x10: 500, mem: 100 },
        { name: "rev", cpu_x10: 50, mem: 50 },
      ],
      [
        { name: "main", environment: "default" },
        { name: "rev", environment: "web" },
      ],
      ["default", "web"],
    );
    // default：main 與沒有設定的 auto-1 (歸 default)；CPU 1000 − 1100 → 0，RAM 800 − 400 = 400
    expect(g.envs[0]).toEqual({
      environment: "default",
      cpu_x10: 1000,
      mem: 800,
      swap: null,
      // CPU 600 + 500 > 容器 1000：等比例縮 (600 × 1000 / 1100 = 545.45 → 545、454.5 → 455)
      agents: [
        { name: "main", cpu_x10: 545, mem: 300, swap: 0 },
        { name: "auto-1", cpu_x10: 455, mem: 100, swap: 0 },
      ],
      self: { cpu_x10: 0, mem: 400, swap: null },
    });
    // web 沒在執行：沒有用量，也不列 Agent
    expect(g.envs[1]).toEqual({ environment: "web", cpu_x10: null, mem: null, swap: null, agents: [], self: { cpu_x10: 0, mem: 0, swap: null } });
    expect(g.others).toEqual({ cpu_x10: 40, mem: 100 });
  });

  it("Swap：Agent 為程序的 VmSwap 合計，容器本身 = 容器 − 各 Agent (不小於 0)", () => {
    const g = groupUsage(
      [{ name: "agent", state: "running", cpu_x10: 10, mem_used: 10, swap_used: 1000 }],
      [
        { name: "main", cpu_x10: 1, mem: 1, swap: 300 },
        { name: "rev", cpu_x10: 1, mem: 1 },
      ],
      [],
      ["default"],
    );
    expect(g.envs[0]!.agents.map((a) => a.swap)).toEqual([300, 0]);
    expect(g.envs[0]!.self.swap).toBe(700);
    const over = groupUsage([{ name: "agent", state: "running", cpu_x10: 0, mem_used: 0, swap_used: 100 }], [{ name: "main", cpu_x10: 0, mem: 0, swap: 400 }], [], ["default"]);
    expect(over.envs[0]!.self.swap).toBe(0);
  });

  it("顏色：Environment 依序用一個色系 (4 個後重複)，其中的 Agent 用 6 種深淺 (之後重複)，容器本身最淺", () => {
    expect([shade(0, 0), shade(0, 5), shade(0, 6), shade(1, 0), shade(4, 1), shade(2, null)]).toEqual(["k-e0-a0", "k-e0-a5", "k-e0-a0", "k-e1-a0", "k-e0-a1", "k-e2-self"]);
  });

  it("色調依門檻 (四捨五入到整數)", () => {
    const o = { warn: 70, bad: 85 };
    expect([null, 69.4, 69.5, 84.4, 84.5, 100].map((p) => toneAt(p, o))).toEqual(["ok", "ok", "warn", "warn", "bad", "bad"]);
  });
});

describe("網路與其他", () => {
  it("網域的顯示：小寫、80 與 443 的 port 不寫，其他 port 保留；同網域的 80 與 443 合併", () => {
    expect(["A.Example:443", "a.example:80", "a.example:22", "a.example", "x:4430"].map(hostName)).toEqual(["a.example", "a.example", "a.example:22", "a.example", "x:4430"]);
    const rows = hostRows(
      [
        { agent: "ip", name: "a.example:443", outcome: "blocked" },
        { agent: "ip", name: "A.EXAMPLE:80", outcome: "blocked" },
        { agent: "ip", name: "a.example:22", outcome: "blocked" },
      ],
      [{ environment: "default", ip: "ip" }],
    );
    expect(rows.map((r) => [r.name, r.count])).toEqual([["a.example", 2], ["a.example:22", 1]]);
  });
  it("網站紀錄依網域、Environment、結果彙整：被拒的在前，再依次數；來源 IP 對不到時 Environment 為空", () => {
    const rows = hostRows(
      [
        { agent: "10.231.0.10", name: "a.example:443", outcome: "allowed" },
        { agent: "10.231.0.10", name: "b.example:443", outcome: "blocked" },
        { agent: "10.231.0.10", name: "a.example:443", outcome: "allowed" },
        { agent: "10.231.0.11", name: "a.example:443", outcome: "allowed" },
        { agent: "10.9.9.9", name: "b.example:443", outcome: "blocked" },
        { agent: "10.231.0.10", name: "b.example:443", outcome: "blocked" },
      ],
      [
        { environment: "default", ip: "10.231.0.10" },
        { environment: "web", ip: "10.231.0.11" },
      ],
    );
    expect(rows.map((r) => [r.name, r.environment, r.count, r.blocked, r.last])).toEqual([
      ["b.example", "default", 2, true, 1],
      ["b.example", "", 1, true, 4],
      ["a.example", "default", 2, false, 0],
      ["a.example", "web", 1, false, 3],
    ]);
  });

  it("直方圖：右端算最後一格，範圍外與讀不出的時間略過", () => {
    const t = (ms: number) => new Date(ms).toISOString();
    const from = Date.parse("2026-12-07T00:00:00Z");
    const to = from + 4000;
    expect(histogram([t(from), t(from + 999), t(from + 1000), t(to), t(from - 1), t(to + 1), "x"], from, to, 4)).toEqual([2, 1, 0, 1]);
    expect(histogram([t(from)], from, from, 4)).toEqual([0, 0, 0, 0]);
    expect(histogram([t(from)], from, to, 0)).toEqual([]);
  });

  it("等了幾分鐘、數量的精簡寫法", () => {
    const now = Date.parse("2026-12-07T12:00:00Z");
    expect(waitedMinutes("2026-12-07T11:18:01Z", now)).toBe(41);
    expect(waitedMinutes("2026-12-07T12:00:30Z", now)).toBe(0);
    expect(waitedMinutes("bad", now)).toBeNull();
    expect([0, 999, 1000, 1234, 9999, 10_000, 12_345, 999_999, 1_234_567].map(compact)).toEqual(["0", "999", "1.0k", "1.2k", "10k", "10k", "12k", "1.0M", "1.2M"]);
  });
});

describe("repoState", () => {
  it("未提交的變更 > 未推送的 commit 數 > 推送狀態", () => {
    expect(repoState({ state: "synced", ahead: 0, dirty: true })).toEqual({ text: "有未提交的變更", warn: true });
    expect(repoState({ state: "diverged", ahead: 3, dirty: false })).toEqual({ text: "3 個未推送 commit", warn: true });
    expect(repoState({ state: "diverged", ahead: null, dirty: null })).toEqual({ text: "與 origin 不同", warn: true });
    expect(repoState({ state: "synced", ahead: 0, dirty: false })).toEqual({ text: "已推送", warn: false });
    expect(repoState({ state: "no_remote" })).toEqual({ text: "未推送過", warn: true });
    expect(repoState({ state: "detached", dirty: false })).toEqual({ text: "不在分支上", warn: false });
    expect(repoState({ state: "weird" })).toEqual({ text: "不明", warn: false });
  });
});

describe("systemPercents", () => {
  const c = (state: string, cpu: number, mem: number) => ({ state, cpu_x10: cpu, mem_used: mem });
  it("CPU、RAM 取整台與容器合計較大的；停止的容器不算；磁碟含 workspace", () => {
    const p = systemPercents({
      containers: [c("running", 1000, 4), c("running", 900, 2), c("exited", 9999, 99)],
      cpus: 4,
      mem_total: 16,
      swap_total: 2,
      swap_used: 0.5,
      disk_total: 500,
      disk_used: 365,
      ws_disk_total: 1000,
      ws_disk_used: 900,
      mem_available: 4,
      host_cpu_x10: 2400,
    });
    // CPU max(1900, 2400) / 40 = 60%；RAM max(6, 12) / 16 = 75%
    expect(p).toEqual({ cpu: 60, ram: 75, swap: 25, disk: 73, wsDisk: 90 });
    // 讀不到整台：用容器合計 1900 / 40 = 47.5%、6 / 16 = 37.5%
    const q = systemPercents({ containers: [c("running", 1000, 4), c("running", 900, 2)], cpus: 4, mem_total: 16, swap_total: null, swap_used: null });
    expect([q.cpu, q.ram, q.swap, q.disk, q.wsDisk]).toEqual([47.5, 37.5, null, null, null]);
  });
});

describe("Logs", () => {
  it("等級：結構化的等級優先，沒有時看字樣；路徑、stderr、0 failed、no error 不算", () => {
    const cases: [string, string][] = [
      ["wrote to stderr ok", "info"],
      ["errors=0 retries=0", "info"],
      ['level=info msg="no error"', "info"],
      ["GET /api/errors 200", "info"],
      ["0 failed, 12 passed", "info"],
      ["TCP_DENIED/403 CONNECT evil.example.net:443", "warn"],
      ["request timed out", "warn"],
      ["panicked at src/main.rs", "error"],
      ["task_failed #3", "error"],
      ["2026-12-07T00:00:00Z  WARN uran::daemon: retry", "warn"],
      ["[ERROR] boom", "error"],
      ['{"level":"debug","msg":"failed to x"}', "info"],
      ["level=warn something", "warn"],
      ["connection refused", "warn"],
      ["hook report failed", "error"],
      ["all good", "info"],
    ];
    expect(cases.map(([m]) => logLevel(m))).toEqual(cases.map(([, l]) => l));
  });

  it("合併：新的在前；沒有時間的行沿用同一服務前一行的時間，跟著它", () => {
    const e = (ts: number | null, m: string) => ({ ts_ms: ts, message: m });
    const rows = mergeLogs([
      { svc: "a", entries: [e(1, "a1"), e(null, "a1-trace"), e(3, "a3")] },
      { svc: "b", entries: [e(2, "b2"), e(4, "b4")] },
    ]);
    expect(rows.map((r) => r.e.message)).toEqual(["b4", "a3", "b2", "a1-trace", "a1"]);
  });
});

describe("待處理", () => {
  const base = (over: Record<string, unknown>) =>
    ({
      layout: defaultLayout(),
      dash: { decoys: [], agent_meta: [{ name: "main", environment: "web" }], reviews: [] },
      sys: { outdated: [] },
      pending: [],
      quota: null,
      ...over,
    }) as unknown as Shared;
  const now = Date.parse("2026-12-08T03:00:00Z");
  it("誘餌列出被停的 Agent；配額 80% 以上；image 過舊的略過 key 只用種類；review checklist 未標記完", () => {
    const s = base({
      dash: { decoys: [{ environment: "web", path: "/opt/.env", events: ["open"], at: "2026-12-08T02:00:00Z" }], agent_meta: [{ name: "main", environment: "web" }], reviews: [{ items: 3, tagged: 1 }, { items: 2, tagged: 2 }] },
      quota: { five_hour: { used: 81, resets_at: 1_800_000_123 }, seven_day: { used: 79, resets_at: 1 }, updated: null },
      pending: [{ kind: "image_stale", count: 9, at_ms: null }],
    });
    const a = allAlerts(s, now);
    expect(a.map((x) => x.key)).toEqual(["decoy:web:2026-12-08T02:00:00Z", "quota:5 小時:500000", "image_stale", "review:1"]);
    expect(a[0]!.text).toContain("已停止 main");
    expect(a[0]!.tone).toBe("bad");
    expect(a[3]!.open?.to).toEqual({ kind: "widget", id: "review" });
    // 略過 (隔天天數變了也還在略過)
    const dismissed = base({ pending: [{ kind: "image_stale", count: 10, at_ms: null }], layout: dismiss(defaultLayout(), "image_stale", now) });
    expect(alertsOf(dismissed, now + 3_600_000)).toEqual([]);
    expect(allAlerts(dismissed, now)).toHaveLength(1);
  });
  it("鎖檔讀不到：所有 Environment 不會啟動 (紅)", () => {
    const a = allAlerts(base({ dash: { decoys: null, agent_meta: [], reviews: [] } }), now);
    expect(a.map((x) => [x.key, x.tone])).toEqual([["decoy:unreadable", "bad"]]);
  });
});
