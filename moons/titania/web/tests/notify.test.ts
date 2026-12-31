import { beforeEach, describe, expect, it, vi } from "vitest";
import type { NoticeView } from "../src/api/types";
import { agentNotifyText, claimNotice, coverSide, freshNotices, noticeSwitch, noticeTo, settingsNotifyText, viewingChat, watching } from "../src/lib/notify";
import { parseRoute } from "../src/lib/router";

const CHAT = "0f8fad5b-d9cb-469f-a165-70867728950e";
const n = (id: number, patch: Partial<NoticeView> = {}): NoticeView => ({ id, created: `2026-12-23T00:00:0${id}Z`, agent: "dev", kind: "agent", text: `m${id}`, ...patch });
const keys = (...rows: NoticeView[]) => new Set(rows.map((x) => `${x.id}@${x.created}`));

describe("Agent 的瀏覽器通知", () => {
  it("第一次讀到的不補發；之後只發新的 Agent 通知，舊的在前", () => {
    expect(freshNotices(null, [n(2), n(1)])).toEqual([]);
    expect(freshNotices(new Set(), [n(1)]).map((x) => x.id)).toEqual([1]);
    expect(freshNotices(keys(n(1)), [n(4), n(3, { kind: "secret" }), n(2), n(1)]).map((x) => x.id)).toEqual([2, 4]);
    // 資料庫還原後編號重複：時間不同就是新的
    expect(freshNotices(keys(n(1)), [n(1, { created: "2026-12-24T00:00:00Z" })])).toHaveLength(1);
  });

  it("標題由 Agent 名稱開頭；關閉內容或不受信任時不含 Agent 寫的文字", () => {
    const x = n(1, { text: "3 筆待核准", chat: CHAT, chat_title: "uran" });
    expect(agentNotifyText(x, true)).toEqual({ title: "Agent dev · uran", body: "3 筆待核准" });
    expect(agentNotifyText(n(1), true)).toEqual({ title: "Agent dev", body: "m1" });
    const hidden = { title: "Agent dev", body: "有一則通知，到 uran 看內容" };
    expect(agentNotifyText(x, false)).toEqual(hidden);
    expect(agentNotifyText({ ...x, untrusted: true }, true)).toEqual(hidden);
    expect(agentNotifyText(n(1, { text: "a\u202eb" }), true).body).not.toContain("\u202e");
  });

  it("點了只開啟 uran 的頁面", () => {
    expect(noticeTo(n(1, { chat: CHAT }))).toBe(`#/chats/${CHAT}`);
    expect(noticeTo(n(1))).toBe("#/approvals?show=notice");
  });

  it("正在看的對話，含右分割的 Thread", () => {
    const other = "1f8fad5b-d9cb-469f-a165-70867728950e";
    expect(viewingChat(parseRoute(`#/chats/${CHAT}`), CHAT)).toBe(true);
    expect(viewingChat(parseRoute(`#/chats/${other}?side=${CHAT}`), CHAT)).toBe(true);
    expect(viewingChat(parseRoute(`#/chats/${other}`), CHAT)).toBe(false);
    // 側欄正在看別的分頁：Thread 看不到，主對話還在
    coverSide(true);
    expect(viewingChat(parseRoute(`#/chats/${other}?side=${CHAT}`), CHAT)).toBe(false);
    expect(viewingChat(parseRoute(`#/chats/${other}?side=${CHAT}`), other)).toBe(true);
    coverSide(false);
    expect(viewingChat(parseRoute("#/chats"), undefined)).toBe(false);
  });

  it("Agent 改完設定：跟著「核准通知」，點了到要處理的頁面；其他種類不發", () => {
    const review = n(1, { kind: "claude_review", agent: "uran", text: "the Claude settings of environment web are ready for review" });
    const tuned = n(2, { kind: "tuned", text: 'dev changed its own model: null → "opus"' });
    expect([review, tuned, n(3), n(4, { kind: "secret" })].map((x) => noticeSwitch(x.kind))).toEqual(["approvals", "approvals", "agent", null]);
    expect(freshNotices(new Set(), [tuned, review]).map((x) => x.id)).toEqual([1, 2]);
    expect(noticeTo(review)).toBe("#/environments/web?section=claude");
    expect(noticeTo(tuned)).toBe("#/agents/dev");
    expect(settingsNotifyText(review)).toBe("環境 web 的 Claude 設定改好了，等你檢視");
    // 值由 Agent 選：不寫進標題為 uran 的通知
    expect(settingsNotifyText(tuned)).toBe("Agent dev 改了自己的模型");
    expect(settingsNotifyText({ ...tuned, text: "x" })).toBe("Agent dev 改了自己的設定");
    expect(noticeTo({ ...review, text: "the Claude settings of environment ../x are ready" })).toBe("#/approvals?show=notice");
    expect(watching(parseRoute("#/environments/web?section=claude"), review)).toBe(true);
    expect(watching(parseRoute("#/environments/db"), review)).toBe(false);
    // Agent 自己寫的文字不會被當成等你檢視
    expect(noticeTo(n(1, { text: review.text }))).toBe("#/approvals?show=notice");
  });

  describe("多個分頁只發一次", () => {
    const store = new Map<string, string>();
    beforeEach(() => {
      store.clear();
      vi.stubGlobal("window", { localStorage: { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => void store.set(k, v) } });
    });
    it("同一則第二次為 false；紀錄有上限；內容壞掉時重新開始", () => {
      expect([claimNotice(n(1)), claimNotice(n(1)), claimNotice(n(2))]).toEqual([true, false, true]);
      for (let i = 0; i < 150; i++) claimNotice({ id: 100 + i, created: "x" });
      expect(JSON.parse([...store.values()][0]!)).toHaveLength(100);
      store.set([...store.keys()][0]!, "{bad");
      expect(claimNotice(n(1))).toBe(true);
    });
  });
});
