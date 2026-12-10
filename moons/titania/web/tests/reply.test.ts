import { describe, expect, it } from "vitest";
import { actionLabel, approvalRisk } from "../src/lib/approvals";
import { MAX_REPLY, replyDraft } from "../src/lib/reply";

describe("回覆的編輯", () => {
  it("沒有改：不送內容", () => {
    expect(replyDraft("hello", "hello")).toEqual({ text: "hello", edited: false, error: null });
    // CRLF 與 NFC 正規化後相同也算沒有改
    expect(replyDraft("a\nb", "a\r\nb").edited).toBe(false);
    expect(replyDraft("\u00e9", "e\u0301").edited).toBe(false);
    // 原文不是 NFC 或含 CRLF：textarea 原樣送回 (正規化後) 也不算編輯
    expect(replyDraft("e\u0301", "e\u0301").edited).toBe(false);
    expect(replyDraft("e\u0301", "\u00e9").edited).toBe(false);
    expect(replyDraft("a\r\nb\rc", "a\nb\nc").edited).toBe(false);
    expect(replyDraft("a\r\nb", "a\r\nb")).toEqual({ text: "a\nb", edited: false, error: null });
    expect(replyDraft("\u1100\u1161", "\uac00").edited).toBe(false);
    // 正規化後仍不同才算
    expect(replyDraft("e\u0301", "e").edited).toBe(true);
  });

  it("改過：檢查空白、上限、隱藏字元", () => {
    expect(replyDraft("a", "b")).toEqual({ text: "b", edited: true, error: null });
    expect(replyDraft("a", "x\n\tcode").error).toBeNull();
    expect(replyDraft("a", " \n\t").error).toBe("回覆不可空白");
    expect(replyDraft("a", "x".repeat(MAX_REPLY)).error).toBeNull();
    // 上限以 UTF-8 bytes 計算
    expect(replyDraft("a", "中".repeat(MAX_REPLY / 3 + 1)).error).toBe("回覆超過 64 KiB");
    for (const bad of ["a\u202eb", "a\u200bb", "a\u0000b", "a\u2066b", "a\ufeffb", "a\u00adb", "a\u{e0041}b"]) {
      expect(replyDraft("a", bad).error, JSON.stringify(bad)).toBe("回覆含隱藏字元");
    }
  });

  it("核准的動作名稱與風險", () => {
    expect(actionLabel("reply")).toBe("回覆審查");
    expect(approvalRisk("reply").risk).toBe("medium");
  });
});
