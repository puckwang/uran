import chatRs from "../../../../core/src/commands/chat.rs?raw";
import { describe, expect, it } from "vitest";
import type { ChatView } from "../src/api/types";
import { boardVisible, byNeed, needsYou, THREAD_GROUPS, threadMeta } from "../src/components/ThreadBoard";
import { canClose, canReopen, foldLabel, foldRows, hiddenItem, quietItem, spawnedThread, stoppedItem, type Item } from "../src/lib/chat";

const t = (state: string) => ({ state }) as unknown as ChatView;
const tool = (result: { text: string; error: boolean } | null, name = "mcp__uran__spawn_thread"): Item => ({ kind: "tool", seq: 1, tool: name, input: "", inputTruncated: false, summary: "", result: result && { ...result, truncated: false }, startedMs: null });
const ID = "0f8fad5b-d9cb-469f-a165-70867728950e";

describe("Thread 面板", () => {
  it("每個狀態恰好屬於一組；等你回答與失敗都在「等你處理」", () => {
    for (const s of ["waiting", "failed", "review", "running", "idle", "closed"]) {
      expect(THREAD_GROUPS.filter((g) => g.states.includes(s))).toHaveLength(1);
    }
    expect(THREAD_GROUPS.map((g) => g.title)).toEqual(["處理中", "已封存"]);
    expect(THREAD_GROUPS[1]).toMatchObject({ states: ["closed"], folded: true });
  });
  it("等你回答的排最前，其他依更新時間", () => {
    const c = (id: string, state: string, updated_ms: number) => ({ id, state, updated_ms }) as unknown as ChatView;
    expect([c("a", "running", 3), c("b", "waiting", 1), c("c", "failed", 5), c("d", "waiting", 2)].sort(byNeed).map((x) => x.id)).toEqual(["d", "b", "c", "a"]);
  });
  it("收起時的點：有等你回答或失敗的 Thread", () => {
    expect(needsYou([t("idle"), t("review")])).toBe(false);
    expect(needsYou([t("idle"), t("failed")])).toBe(true);
    expect(needsYou([t("waiting")])).toBe(true);
  });
  it("卡片的說明：任務 #N · Agent · model · effort，沒有的省略", () => {
    expect(threadMeta({ task_id: 12, agent: "dev", model: "opus", effort: "high" })).toBe("任務 #12 · dev · opus · high");
    expect(threadMeta({ task_id: null, agent: "dev", model: null })).toBe("dev");
    expect(threadMeta({ task_id: 3, agent: "dev", model: "", effort: null })).toBe("任務 #3 · dev");
  });
  it("封存與取消封存", () => {
    expect(["idle", "review", "failed"].every(canClose)).toBe(true);
    expect(canClose("running") || canClose("closed")).toBe(false);
    expect(canReopen("closed")).toBe(true);
    expect(canReopen("idle")).toBe(false);
  });
  it("主對話裡 spawn_thread 的結果連到 Thread；id 不合格式、失敗、別的 tool 都不連", () => {
    expect(spawnedThread(tool({ text: JSON.stringify({ thread_id: ID, agent: "dev" }), error: false }))).toEqual({ id: ID, agent: "dev" });
    expect(spawnedThread(tool({ text: JSON.stringify({ thread_id: ID.toUpperCase() }), error: false }))).toBeNull();
    // miranda 給 agent 的精簡文字 (key: value)
    expect(spawnedThread(tool({ text: `agent: dev\nthread_id: ${ID}\ntitle: x`, error: false }))).toEqual({ id: ID, agent: "dev" });
    expect(spawnedThread(tool({ text: `thread_id: ${ID.toUpperCase()}`, error: false }))).toBeNull();
    expect(spawnedThread(tool({ text: `x thread_id: ${ID}`, error: false }))).toBeNull();
    expect(spawnedThread(tool({ text: JSON.stringify({ thread_id: `../${ID}` }), error: false }))).toBeNull();
    // 在其他主機開的
    for (const s of [":", "/"]) expect(spawnedThread(tool({ text: JSON.stringify({ thread_id: `vm${s}${ID}`, agent: `vm${s}dev` }), error: false }))).toEqual({ id: ID, host: "vm", agent: `vm${s}dev` });
    for (const bad of [`a/b/${ID}`, `VM/${ID}`, `./${ID}`, `/${ID}`]) expect(spawnedThread(tool({ text: JSON.stringify({ thread_id: bad }), error: false })), bad).toBeNull();
    expect(spawnedThread(tool({ text: "not json", error: false }))).toBeNull();
    expect(spawnedThread(tool({ text: JSON.stringify({ thread_id: ID }), error: true }))).toBeNull();
    expect(spawnedThread(tool(null))).toBeNull();
    expect(spawnedThread(tool({ text: JSON.stringify({ thread_id: ID }), error: false }, "mcp__uran__read_thread"))).toBeNull();
  });
  it("面板：沒選過時有 Thread 等你處理才打開；選過的依你的選擇", () => {
    expect(boardVisible("auto", [t("idle"), t("review")])).toBe(false);
    expect(boardVisible("auto", [t("failed")])).toBe(true);
    expect(boardVisible("hidden", [t("waiting")])).toBe(false);
    expect(boardVisible("shown", [])).toBe(true);
  });
  it("你停止的回合：一般對話與折疊的主對話都顯示；agent 自己寫同一句不算", () => {
    expect(chatRs).toContain('STOPPED_BY_USER: &str = "stopped by the user"');
    const end = (text: string, durationMs: number | null, error = false): Item => ({ kind: "end", seq: 1, text, error, truncated: false, durationMs, tokens: null });
    expect([end("stopped by the user", null), end("stopped by the user", 900), end("ok", null), end("stopped by the user", null, true), undefined].map(stoppedItem)).toEqual([true, false, false, false, false]);
    expect(foldRows([end("stopped by the user", null)], true)).toHaveLength(1);
    expect(chatRs).toContain('STOPPED_BY_COORDINATOR: &str = "stopped by the coordinator chat"');
    expect([end("stopped by the coordinator chat", null), end("stopped by the coordinator chat", 900)].map(stoppedItem)).toEqual([true, false]);
    expect(foldRows([end("stopped by the user", 900)], false)).toHaveLength(0);
  });
  it("主對話折疊成功的 Thread 操作；正常的回合結束不顯示，失敗的回合照常顯示", () => {
    const ok = { text: "{}", error: false };
    const end = (seq: number, error = false): Item => ({ kind: "end", seq, text: "", error, truncated: false, durationMs: 1000, tokens: null });
    const text = (seq: number): Item => ({ kind: "text", seq, text: "x", truncated: false });
    const read = { ...tool(ok, "mcp__uran__read_thread"), seq: 2 };
    expect(quietItem(read)).toBe(true);
    expect(quietItem(tool({ text: "x", error: true }, "mcp__uran__read_thread"))).toBe(false);
    expect(quietItem(tool(ok))).toBe(false);
    expect(quietItem(tool(ok, "Bash"))).toBe(false);
    expect(quietItem(end(1, true))).toBe(false);
    expect(hiddenItem(end(1))).toBe(true);
    expect(hiddenItem(end(1, true))).toBe(false);
    const items = [text(1), read, { ...tool(ok, "mcp__uran__message_thread"), seq: 3 }, end(4), text(5), end(6), end(7, true)];
    const rows = foldRows(items, true, 10);
    expect(rows.map((r) => [r.kind, r.index, r.kind === "fold" ? r.items.length : 1])).toEqual([
      ["item", 10, 1],
      ["fold", 11, 2],
      ["item", 14, 1],
      ["item", 16, 1],
    ]);
    // 一般對話不折，正常的回合結束一樣不顯示
    const plain = foldRows(items, false);
    expect(plain.every((r) => r.kind === "item")).toBe(true);
    expect(plain.map((r) => r.index)).toEqual([0, 1, 2, 4, 6]);
  });
  it("預設隱藏 tool 呼叫：連續的 tool 折成一列，開了 Thread 的 spawn_thread、文字、權限詢問不折", () => {
    const text = (seq: number): Item => ({ kind: "text", seq, text: "x", truncated: false });
    const bash = (seq: number, error = false): Item => ({ ...tool({ text: "", error }, "Bash"), seq });
    const spawn: Item = { ...tool({ text: JSON.stringify({ thread_id: ID }), error: false }), seq: 5 };
    const permit: Item = { kind: "permit", seq: 7, tool: "Bash", input: "", truncated: false, allow: null, reason: "", answeredMs: null };
    const running: Item = { ...tool(null, "Read"), seq: 8 };
    const items = [text(1), bash(2), bash(3, true), text(4), spawn, bash(6), permit, running];
    const rows = foldRows(items, false, 0, true);
    expect(rows.map((r) => [r.kind, r.index, r.kind === "fold" ? r.items.length : 1])).toEqual([
      ["item", 0, 1],
      ["fold", 1, 2],
      ["item", 3, 1],
      ["item", 4, 1],
      ["fold", 5, 1],
      ["item", 6, 1],
      ["fold", 7, 1],
    ]);
    expect(foldRows(items, false, 0, false).every((r) => r.kind === "item")).toBe(true);
    expect(foldLabel([bash(2), bash(3, true)])).toBe("2 個 tool 呼叫、1 個失敗");
    const ok = { text: "{}", error: false };
    expect(foldLabel([{ ...tool(ok, "mcp__uran__read_thread"), seq: 1 }, bash(2)])).toBe("1 個 Thread 操作、1 個 tool 呼叫");
  });
});
