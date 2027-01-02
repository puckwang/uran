import { describe, expect, it } from "vitest";
import type { QuotaView } from "../src/api/types";
import { approvalLink } from "../src/pages/Chats";
import { agentSections, chatRing, hiddenConfirms, hiddenRuns, navAgent, navChats, type RemoteItem, remoteItems, SECTION, sectionShown, sectionWaits, threadsRunning, threadsWaiting, withRemotes, withRuns } from "../src/components/NavChats";
import type { AgentView, ChatView, FlowRun } from "../src/api/types";
import type { ChatGroup } from "../src/lib/chat";
import type { OnHost } from "../src/lib/hosts";
import { quotaText } from "../src/components/Shell";
import { parseFolded } from "../src/lib/prefs";

describe("左側導覽的對話清單", () => {
  const rows = [
    { id: "a", parent: null, state: "idle", agent: "main" },
    { id: "b", parent: "a", state: "waiting", agent: "dev" },
    { id: "c", state: "running", agent: "dev" },
    { id: "d", parent: null, state: "closed", agent: "main" },
    { id: "e", parent: "a", state: "closed", agent: "dev" },
  ];
  type Group = ChatGroup<{ id: string }>;
  const flat = (gs: Group[]) => gs.flatMap((g) => [g.chat.id, ...g.threads.map((t) => `${g.chat.id}>${t.level}:${t.chat.id}`)]);
  it("Thread 收在開它的對話底下；已封存的不列，開著的例外", () => {
    expect(flat(navChats(rows))).toEqual(["a", "a>1:b", "c"]);
    expect(flat(navChats(rows, "", new Set(), "e"))).toEqual(["a", "a>1:b", "a>1:e", "c"]);
    expect(flat(navChats(rows, "", new Set(), "d"))).toEqual(["a", "a>1:b", "c", "d"]);
    const closed = [{ id: "m", state: "closed" }, { id: "t", parent: "m", state: "closed" }, { id: "gone", parent: "zz", state: "closed" }];
    expect(flat(navChats(closed))).toEqual([]);
    expect(flat(navChats(closed, "", new Set(), "t"))).toEqual(["t"]);
  });
  it("上一層已封存的 Thread 仍列出：收到再上一層沒封存的底下，都封存了就自成一列", () => {
    const late = [{ id: "x", state: "idle" }, { id: "m", state: "closed" }, { id: "t", parent: "m", state: "waiting" }];
    expect(flat(navChats(late))).toEqual(["t", "x"]);
    expect(flat(navChats(late, "", new Set(), "m"))).toEqual(["m", "m>1:t", "x"]);
    const mid = [{ id: "m", state: "idle" }, { id: "t1", parent: "m", state: "closed" }, { id: "t2", parent: "t1", state: "running" }];
    expect(flat(navChats(mid))).toEqual(["m", "m>1:t2"]);
    expect(flat(navChats(mid, "", new Set(), "t1"))).toEqual(["m", "m>1:t1", "m>2:t2"]);
    // 資料互相指向也不會停不下來
    expect(flat(navChats([{ id: "p", parent: "q", state: "closed" }, { id: "q", parent: "p", state: "closed" }, { id: "r", parent: "p", state: "idle" }]))).toEqual(["r"]);
  });
  it("主對話的待追認含沒列出的 Thread，列出的各標各的", () => {
    const n = { own: new Map([["m", 1], ["t", 2], ["u", 4]]), all: new Map([["m", 7], ["t", 2], ["u", 4]]) };
    const row = (id: string) => ({ chat: { id } });
    expect([[], [row("t")], [row("t"), row("u")]].map((l) => hiddenConfirms("m", l, n))).toEqual([7, 5, 1]);
    expect(hiddenConfirms("none", [], n)).toBe(0);
  });
  it("有 Thread 等你的那組排最上面，其他依整組最近的活動", () => {
    const deep = [{ id: "x", state: "idle" }, { id: "t2", parent: "t1", state: "waiting" }, { id: "m", state: "idle" }, { id: "t1", parent: "m", state: "idle" }];
    expect(flat(navChats(deep))).toEqual(["m", "m>1:t1", "m>2:t2", "x"]);
    // 剛有動靜的 Thread 不會跟著閒置的主對話沉下去
    const busy = [{ id: "t", parent: "m", state: "running" }, { id: "x", state: "idle" }, { id: "m", state: "idle" }];
    expect(flat(navChats(busy))).toEqual(["m", "m>1:t", "x"]);
  });
  it("Thread (含下層) 等你時標在最上層的主對話；另外要排最前的對話 (流程等你)", () => {
    const deep = [{ id: "x", state: "idle" }, ...rows, { id: "t1", parent: "c", state: "idle" }, { id: "t2", parent: "t1", state: "waiting" }, { id: "loop", parent: "loop", state: "waiting" }, { id: "gone", parent: "zz", state: "waiting" }];
    expect([...threadsWaiting(deep)].sort()).toEqual(["a", "c"]);
    expect(navChats(rows, "", new Set(["c"])).map((g) => g.chat.id)).toEqual(["a", "c"]);
    expect(navChats([{ id: "p", state: "idle" }, { id: "q", state: "idle" }], "", new Set(["q"])).map((g) => g.chat.id)).toEqual(["q", "p"]);
  });
  it("執行中的 Thread (含下層) 算在上面每一層，不含自己；底下列出的扣掉", () => {
    const run = (id: string, parent: string | null, state = "running") => ({ id, parent, state });
    const all = [run("a", null, "idle"), run("a1", "a"), run("a2", "a1"), run("a3", "a", "idle"), run("b", null), run("c", null, "idle"), run("c1", "c", "waiting"), run("loop", "loop"), run("gone", "zz")];
    const n = threadsRunning(all);
    expect([...n]).toEqual([["a", 2], ["a1", 1]]);
    const listed = (...ids: string[]) => ids.map((id) => ({ chat: all.find((c) => c.id === id)! }));
    expect([hiddenRuns("a", [], n), hiddenRuns("a", listed("a1", "a3"), n), hiddenRuns("a", listed("a1", "a2", "a3"), n), hiddenRuns("b", [], n)]).toEqual([2, 1, 0, 0]);
    // 主對話被篩掉：中間那層自成一列，標它底下的
    expect(hiddenRuns("a1", [], n)).toBe(1);
  });
  it("依 Agent 篩選：主對話被篩掉的 Thread 自成一列", () => {
    expect(flat(navChats(rows, "dev"))).toEqual(["b", "c"]);
    // 篩選的 Agent 已經沒有對話 (刪除、改名)：當成全部
    expect(navAgent(["dev", "main"], "dev")).toBe("dev");
    expect(navAgent(["main"], "dev")).toBe("");
    expect(flat(navChats(rows, "nobody"))).toEqual([]);
  });
  it("頭像外框：完成綠、執行中藍 (轉圈)、等你琥珀、閒置黑、封存灰、失敗紅；未知狀態當閒置", () => {
    expect(["review", "running", "waiting", "idle", "closed", "failed", "x"].map(chatRing)).toEqual(["done", "live", "wait", "idle", "off", "bad", "idle"]);
  });
});

describe("左側導覽依 Agent 分群", () => {
  const chat = (id: string, agent: string, state = "idle", host?: string) => ({ id, agent, state, ...(host ? { host } : {}) });
  const group = (c: ReturnType<typeof chat>, ...threads: ReturnType<typeof chat>[]) => ({ chat: c, threads: threads.map((t) => ({ chat: t, level: 1 })) });
  it("Thread 跟著主對話；這台電腦的在前，再依主機與名稱，不隨活動跳動；同名的 Agent 依主機分開", () => {
    const groups = [group(chat("r", "reviewer", "idle", "vm")), group(chat("m1", "main"), chat("t", "auto-1")), group(chat("x", "main", "idle", "build-box")), group(chat("a", "auto-1")), group(chat("m2", "main"))];
    const got = agentSections(groups);
    expect(got.map((s) => [s.key, s.groups.map((g) => g.chat.id)])).toEqual([["auto-1", ["a"]], ["main", ["m1", "m2"]], ["build-box/main", ["x"]], ["vm/reviewer", ["r"]]]);
    expect(got[1]!.groups[0]!.threads.map((t) => t.chat.id)).toEqual(["t"]);
    expect(agentSections([...groups].reverse()).map((s) => s.key)).toEqual(got.map((s) => s.key));
    expect(agentSections([])).toEqual([]);
  });
  it("先列 5 段；後面等你的、流程等你的與開著的 (含它的 Thread) 也列出", () => {
    const groups = Array.from({ length: 10 }, (_, i) => group(chat(`c${i}`, "main", i === 6 ? "waiting" : "idle"), ...(i === 8 ? [chat("t8", "dev")] : [])));
    const ids = (current: string | null, waiting: string[] = []) => sectionShown(groups, current, new Set(waiting)).map((g) => g.chat.id);
    const first = ["c0", "c1", "c2", "c3", "c4"];
    expect(first).toHaveLength(SECTION);
    expect(ids(null)).toEqual([...first, "c6"]);
    expect(ids("t8", ["c7"])).toEqual([...first, "c6", "c7", "c8"]);
    expect(ids("c9")).toEqual([...first, "c6", "c9"]);
    // 收合時標題標出的 (未讀、待追認) 展開後也列出，含 Thread 的
    expect(sectionShown(groups, null, new Set(), (c) => c.id === "t8" || c.id === "c5").map((g) => g.chat.id)).toEqual([...first, "c5", "c6", "c8"]);
  });
  const far = (remote: string, last_ms: number, agent = "main", host?: string): RemoteItem => ({ remote, agent, host, title: remote, last_ms });
  it("遠端對話：各 Agent 的合在一起，新的在前；看不到內容的不列", () => {
    const agent = (name: string, chats: { id?: string; title: string; last_ms: number }[] | null, host?: string) => ({ name, host, ...(chats ? { remote: { state: "on", chats } } : {}) }) as OnHost<AgentView>;
    const got = remoteItems([agent("main", [{ id: "a", title: "A", last_ms: 30 }, { title: "x", last_ms: 99 }, { id: "b", title: "", last_ms: 10 }]), agent("dev", null), agent("main", [{ id: "c", title: "C", last_ms: 20 }], "vm")]);
    expect(got).toEqual([far("a", 30), far("c", 20, "main", "vm"), far("b", 10)].map((r, i) => ({ ...r, title: ["A", "C", ""][i] })));
  });
  it("遠端對話依時間排在對話與流程之間，不排在等你的之前；對話原本的順序不變", () => {
    const c = (id: string, updated_ms: number, state = "idle") => ({ chat: { id, state, updated_ms }, threads: [] }) as unknown as ChatGroup<OnHost<ChatView>>;
    const run = { id: 1, chat: null, status: "running", updated_ms: 45 } as unknown as OnHost<FlowRun>;
    const waiting = new Set(["f"]);
    const open = withRuns([c("w", 5, "waiting"), c("f", 6), c("x", 50), c("y", 40)], [run], waiting);
    const ids = withRemotes(open, [far("r1", 90), far("r2", 44), far("r3", 1)], waiting).map((x) => ("remote" in x ? x.remote : "threads" in x ? x.chat.id : "run"));
    expect(ids).toEqual(["w", "f", "r1", "x", "run", "r2", "y", "r3"]);
  });
  it("分群：遠端對話在它的 Agent 那群，沒有其他對話的 Agent 也成一群；超過 5 段時只留開著的", () => {
    const groups = [group(chat("m1", "main"))];
    const got = agentSections(groups, [far("r1", 3), far("r2", 2, "dev"), far("r3", 1, "main", "vm")]);
    expect(got.map((s) => [s.key, s.groups.length, s.remotes.map((r) => r.remote)])).toEqual([["dev", 0, ["r2"]], ["main", 1, ["r1"]], ["vm/main", 0, ["r3"]]]);
    const rows = Array.from({ length: 8 }, (_, i) => far(`r${i}`, 9 - i));
    expect(sectionShown(rows, "r7", new Set()).map((r) => r.remote)).toEqual(["r0", "r1", "r2", "r3", "r4", "r7"]);
  });
  it("等你的段數：對話與 Thread 各算一段；主對話因流程或沒列出的 Thread 在等時算一段，不重複算", () => {
    const groups = [group(chat("a", "main", "waiting"), chat("a1", "dev", "waiting"), chat("a2", "dev")), group(chat("b", "main")), group(chat("c", "main"))];
    expect(sectionWaits(groups, new Set())).toBe(2);
    expect(sectionWaits(groups, new Set(["a", "b"]))).toBe(3);
  });
  it("收合的群：只認 Agent 與 主機/Agent，去掉重複與不合格的", () => {
    expect(parseFolded("main,vm/main,main,,../x,<b>,a/b/c,Main")).toBe("main,vm/main");
    expect(parseFolded(null)).toBe("");
    expect(parseFolded(Array.from({ length: 300 }, (_, i) => `a${i}`).join(",")).split(",")).toHaveLength(200);
  });
});

describe("頂列的配額用量", () => {
  const now = 1_000_000;
  const q = (five: number | null, week: number | null, resets = now + 600): QuotaView => ({
    agent: "main",
    updated: now,
    five_hour: five === null ? null : { used: five, resets_at: resets },
    seven_day: week === null ? null : { used: week, resets_at: resets + 86400 },
  });
  it("沒有回報或都已重置時不顯示", () => {
    expect(quotaText(null, now)).toBeNull();
    expect(quotaText(q(null, null), now)).toBeNull();
    expect(quotaText(q(50, null, now - 1), now)).toBeNull();
  });
  it("5 小時與 7 天；色調依較高的一個，門檻同總覽 (預設 70%、85%，可傳入)", () => {
    expect(quotaText(q(12, 40), now)).toMatchObject({ text: "5h 12% · 7d 40%", tone: "ok" });
    expect(quotaText(q(69, null), now)).toMatchObject({ text: "5h 69%", tone: "ok" });
    expect(quotaText(q(70, 10), now)?.tone).toBe("warn");
    expect(quotaText(q(10, 85), now)?.tone).toBe("bad");
    expect(quotaText(q(70, 10), now, { warn: 75, bad: 90 })?.tone).toBe("ok");
    expect(quotaText(q(10, 90), now, { warn: 75, bad: 90 })?.tone).toBe("bad");
  });
  it("hover 的提示：5h、7d 各一行，已用、剩多久與重置時間", () => {
    const tip = quotaText(q(12, 40), now)!.tip.split("\n");
    expect(tip[0]).toMatch(/^5h：已用 12%，10 分後重置 \(\d{2}:\d{2}\)$/);
    expect(tip[1]).toMatch(/^7d：已用 40%，1 天 0 小時後重置 \(\d{2}\/\d{2} \d{2}:\d{2}\)$/);
    expect(tip[2]).toBe("訂閱配額，agent 回報");
  });
});

describe("檢視並核准的連結", () => {
  const thread = { id: "t", agent: "dev" };
  it("右分割的 Thread：左側的主對話不變", () => {
    expect(approvalLink(thread, { id: "m" }, false)).toBe("#/chats/m?side=approvals");
    expect(approvalLink({ id: "m", agent: "main" }, undefined, false)).toBe("#/chats/m?side=approvals");
  });
  it("放不下左右分割：這個 Agent 的核准頁", () => {
    expect(approvalLink(thread, { id: "m" }, true)).toBe("#/approvals?agent=dev");
  });
});
