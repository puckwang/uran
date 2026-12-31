import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { chatDraft, clearChatDrafts, draftOwner, INTERNAL, markSending, NEW, restoreDrafts, setChatDraft, setDraftOwner, STASH_KEY, stashDrafts, stashOnReload, takeChatDraft } from "../src/lib/chatDrafts";
import { replying, setReplying } from "../src/lib/replying";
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

describe("重新載入前暫存草稿", () => {
  const items = new Map<string, string>();
  beforeEach(() => {
    items.clear();
    clearChatDrafts();
    setDraftOwner("uran");
    vi.stubGlobal("sessionStorage", {
      getItem: (k: string) => items.get(k) ?? null,
      setItem: (k: string, v: string) => void items.set(k, v),
      removeItem: (k: string) => void items.delete(k),
    });
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    clearChatDrafts();
    setDraftOwner(null);
  });

  /** 新的頁面：記憶體是空的 */
  const fresh = () => {
    clearChatDrafts();
    setDraftOwner(null);
  };

  it("讀回草稿與帳號，讀完立即刪除", () => {
    setChatDraft("a", "第一段\n<b>");
    setChatDraft(NEW, "新的");
    expect(stashDrafts()).toBe(true);
    fresh();
    restoreDrafts();
    expect([chatDraft("a"), chatDraft(NEW), draftOwner()]).toEqual(["第一段\n<b>", "新的", "uran"]);
    expect(items.size).toBe(0);
  });

  it("沒有草稿時不寫", () => {
    expect(stashDrafts()).toBe(true);
    expect(items.size).toBe(0);
  });

  it("正在回覆的那一則跟著草稿；格式不符的丟掉", () => {
    setDraftOwner("uran");
    const to = { seq: 3, who: "agent" as const, text: "要合併嗎？" };
    setChatDraft("a", "可以");
    setReplying("a", to);
    expect(stashDrafts()).toBe(true);
    clearChatDrafts();
    expect(replying("a")).toBeNull();
    restoreDrafts();
    expect([chatDraft("a"), replying("a")]).toEqual(["可以", to]);
    clearChatDrafts();
    items.set(STASH_KEY, JSON.stringify({ owner: "uran", drafts: [["a", "x"]], replies: [["a", { seq: "3", who: "agent", text: "x" }], ["b", to], null] }));
    restoreDrafts();
    expect([replying("a"), replying("b")]).toEqual([null, null]);
  });

  it("正在送出的不暫存，送完 (失敗) 後照常暫存", () => {
    setChatDraft(NEW, "送出中");
    setChatDraft("a", "x");
    const done = markSending(NEW);
    expect(stashDrafts()).toBe(true);
    expect(JSON.parse(items.get(STASH_KEY)!)).toEqual({ owner: "uran", drafts: [["a", "x"]] });
    done();
    stashDrafts();
    expect(JSON.parse(items.get(STASH_KEY)!).drafts).toHaveLength(2);
  });

  /** 現在會暫存的內容 */
  const stashed = (): Record<string, string> => {
    items.clear();
    stashDrafts();
    const raw = items.get(STASH_KEY);
    return raw === undefined ? {} : Object.fromEntries(JSON.parse(raw).drafts);
  };

  it("按下重新載入之後：打的字留著，被中斷而還原的不留；再改過的算新的", () => {
    let leave = () => {};
    const add = vi.fn((_: string, f: () => void) => (leave = f));
    vi.stubGlobal("window", { addEventListener: add });
    setChatDraft("a", "abc");
    setChatDraft("c", "送出中");
    const restore = takeChatDraft("c");
    setChatDraft("d", "送出中");
    const restoreD = takeChatDraft("d");
    setChatDraft("d", "等待時打的");
    setChatDraft("e", "回答");
    const done = markSending("e");
    stashOnReload();
    setChatDraft("a", "abc def");
    setChatDraft("b", "新打的");
    restore();
    restoreD();
    done();
    leave();
    expect(Object.fromEntries(JSON.parse(items.get(STASH_KEY)!).drafts)).toEqual({ a: "abc def", b: "新打的", d: "等待時打的" });
    setChatDraft("c", "改過");
    expect(stashed().c).toBe("改過");
    // 沒有離開而再按一次：這時送出失敗的都看得到，照常保留；登記的是同一個函式
    stashOnReload();
    expect(stashed()).toEqual({ a: "abc def", b: "新打的", c: "改過", d: "送出中\n等待時打的", e: "回答" });
    expect(add.mock.calls[0]).toEqual(add.mock.calls[1]);
    expect(add.mock.calls[0]![0]).toBe("pagehide");
  });

  it("internal note 的勾選：沒有送出的留著，正在送出與被中斷的只跟著新打的文字", () => {
    vi.stubGlobal("window", { addEventListener: () => undefined });
    const flag = `g${INTERNAL}`;
    // 先勾選、還沒打字：重新載入後不會變成公開留言
    setChatDraft(flag, "1");
    expect(stashed()).toEqual({ [flag]: "1" });
    setChatDraft("g", "內部");
    const restore = takeChatDraft("g");
    const done = markSending(flag);
    expect(stashed()).toEqual({});
    setChatDraft("g", "下一則內部");
    const next = { g: "下一則內部", [flag]: "1" };
    expect(stashed()).toEqual(next);
    stashOnReload();
    // 同 GitLab 的 Composer：還原、勾回來，最後取消標記
    restore();
    setChatDraft(flag, "1");
    done();
    expect(stashed()).toEqual(next);
    // 沒有新打的文字：不留下單獨的勾選
    setChatDraft("g", "");
    setChatDraft("g", "再一則");
    const again = takeChatDraft("g");
    const end = markSending(flag);
    again();
    setChatDraft(flag, "1");
    end();
    expect(stashed()).toEqual({});
  });

  it("上一次的暫存沒有讀走 (重新載入沒有完成)：再暫存時不留下舊的", () => {
    setChatDraft("a", "已送出");
    stashDrafts();
    setChatDraft("a", "");
    expect(stashDrafts()).toBe(true);
    expect(items.size).toBe(0);
  });

  it("放不下時回 false", () => {
    vi.stubGlobal("sessionStorage", { removeItem: () => undefined, setItem: () => { throw new Error("quota"); } });
    setChatDraft("a", "x");
    expect(stashDrafts()).toBe(false);
  });

  it.each(["{", "null", "[]", '{"drafts":[["a","x"]]}', '{"owner":1,"drafts":[["a","x"]]}', '{"owner":"uran","drafts":[["a","x"],["b",1]]}', '{"owner":"uran","drafts":{"a":"x"}}'])("格式不符整份丟掉並刪除：%s", (raw) => {
    fresh();
    items.set(STASH_KEY, raw);
    restoreDrafts();
    expect([chatDraft("a"), draftOwner(), items.size]).toEqual(["", null, 0]);
  });
});
