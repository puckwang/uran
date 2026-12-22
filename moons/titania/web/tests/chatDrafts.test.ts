import { beforeEach, describe, expect, it } from "vitest";
import { chatDraft, clearChatDrafts, NEW, setChatDraft, takeChatDraft } from "../src/lib/chatDrafts";
import { clearChatCache } from "../src/lib/useChat";

describe("對話的草稿", () => {
  beforeEach(clearChatDrafts);

  it("每段對話各自保留", () => {
    setChatDraft("a", "第一段");
    setChatDraft(NEW, "新的");
    expect([chatDraft("a"), chatDraft("b"), chatDraft(NEW)]).toEqual(["第一段", "", "新的"]);
    setChatDraft("a", "");
    expect(chatDraft("a")).toBe("");
  });

  it("送出失敗還原，送出期間又打的字接在後面", () => {
    setChatDraft("a", "這句");
    takeChatDraft("a")();
    expect(chatDraft("a")).toBe("這句");
    const restore = takeChatDraft("a");
    expect(chatDraft("a")).toBe("");
    setChatDraft("a", "下一句");
    restore();
    expect(chatDraft("a")).toBe("這句\n下一句");
  });

  it("登出或換帳號時清除", () => {
    setChatDraft("a", "x");
    clearChatDrafts();
    expect(chatDraft("a")).toBe("");
    // 送出期間登出：清除之後才失敗，不把草稿放回來
    setChatDraft("a", "x");
    const restore = takeChatDraft("a");
    clearChatDrafts();
    restore();
    expect(chatDraft("a")).toBe("");
  });

  it("session 到期 (清除對話的快取) 時留著，送出失敗也還原：同一個帳號重新登入後還在", () => {
    setChatDraft("a", "x");
    const restore = takeChatDraft("a");
    clearChatCache();
    restore();
    expect(chatDraft("a")).toBe("x");
  });
});
