import { describe, expect, it } from "vitest";
import type { QuotaView } from "../src/api/types";
import { approvalLink } from "../src/pages/Chats";
import { chatRing, hiddenConfirms, navAgent, navChats, threadsWaiting } from "../src/components/NavChats";
import type { ChatGroup } from "../src/lib/chat";
import { quotaText } from "../src/components/Shell";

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
  const ids = (x: { open: Group[]; archived: Group[] }) => [flat(x.open), flat(x.archived)];
  it("Thread 收在開它的對話底下；整組都封存才算已封存", () => {
    expect(ids(navChats(rows))).toEqual([["a", "a>1:b", "a>1:e", "c"], ["d"]]);
    const closed = [{ id: "m", state: "closed" }, { id: "t", parent: "m", state: "closed" }, { id: "gone", parent: "zz", state: "closed" }];
    expect(ids(navChats(closed))).toEqual([[], ["m", "m>1:t", "gone"]]);
    // 主對話已封存，回合中的 Thread 在等你：留在上面
    const late = [{ id: "x", state: "idle" }, { id: "m", state: "closed" }, { id: "t", parent: "m", state: "waiting" }];
    expect(ids(navChats(late))).toEqual([["m", "m>1:t", "x"], []]);
  });
  it("主對話的待確認含沒列出的 Thread，列出的各標各的", () => {
    const n = { own: new Map([["m", 1], ["t", 2], ["u", 4]]), all: new Map([["m", 7], ["t", 2], ["u", 4]]) };
    const row = (id: string) => ({ chat: { id } });
    expect([[], [row("t")], [row("t"), row("u")]].map((l) => hiddenConfirms("m", l, n))).toEqual([7, 5, 1]);
    expect(hiddenConfirms("none", [], n)).toBe(0);
  });
  it("有 Thread 等你的那組排最上面，其他依整組最近的活動", () => {
    const deep = [{ id: "x", state: "idle" }, { id: "t2", parent: "t1", state: "waiting" }, { id: "m", state: "idle" }, { id: "t1", parent: "m", state: "idle" }];
    expect(flat(navChats(deep).open)).toEqual(["m", "m>1:t1", "m>2:t2", "x"]);
    // 剛有動靜的 Thread 不會跟著閒置的主對話沉下去
    const busy = [{ id: "t", parent: "m", state: "running" }, { id: "x", state: "idle" }, { id: "m", state: "idle" }];
    expect(flat(navChats(busy).open)).toEqual(["m", "m>1:t", "x"]);
  });
  it("Thread (含下層) 等你時標在最上層的主對話；另外要排最前的對話 (流程等你)", () => {
    const deep = [{ id: "x", state: "idle" }, ...rows, { id: "t1", parent: "c", state: "idle" }, { id: "t2", parent: "t1", state: "waiting" }, { id: "loop", parent: "loop", state: "waiting" }, { id: "gone", parent: "zz", state: "waiting" }];
    expect([...threadsWaiting(deep)].sort()).toEqual(["a", "c"]);
    expect(navChats(rows, "", new Set(["c"])).open.map((g) => g.chat.id)).toEqual(["a", "c"]);
    expect(navChats([{ id: "p", state: "idle" }, { id: "q", state: "idle" }], "", new Set(["q"])).open.map((g) => g.chat.id)).toEqual(["q", "p"]);
  });
  it("依 Agent 篩選：主對話被篩掉的 Thread 自成一列", () => {
    expect(ids(navChats(rows, "dev"))).toEqual([["b", "c"], ["e"]]);
    // 篩選的 Agent 已經沒有對話 (刪除、改名)：當成全部
    expect(navAgent(["dev", "main"], "dev")).toBe("dev");
    expect(navAgent(["main"], "dev")).toBe("");
    expect(ids(navChats(rows, "nobody"))).toEqual([[], []]);
  });
  it("頭像外框：完成綠、執行中藍 (轉圈)、等你琥珀、閒置黑、封存灰、失敗紅；未知狀態當閒置", () => {
    expect(["review", "running", "waiting", "idle", "closed", "failed", "x"].map(chatRing)).toEqual(["done", "live", "wait", "idle", "off", "bad", "idle"]);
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
