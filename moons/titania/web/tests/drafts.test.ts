import { describe, expect, it } from "vitest";
import type { DraftView } from "../src/api/types";
import { currentIds, draftOrigin, MAX_DRAFTS_SHOWN, originLabel, publishMessage, publishableIds, staleDraft, staleFactLabel } from "../src/lib/drafts";

const d = (id: number, task_id: number | null = null, task_ended = false): DraftView => ({ id, note: "x", truncated: false, path: null, line: null, reply: false, task_id, task_ended });

describe("draft note 的全部送出", () => {
  it("只送出列出的 id", () => {
    expect(publishableIds({ total: 2, drafts: [d(5), d(3)] })).toEqual([5, 3]);
    const max = Array.from({ length: MAX_DRAFTS_SHOWN }, (_, i) => d(i + 1));
    expect(publishableIds({ total: MAX_DRAFTS_SHOWN, drafts: max })).toHaveLength(MAX_DRAFTS_SHOWN);
  });

  it("沒有、超過顯示上限、重複的 id：不送出", () => {
    expect(publishableIds({ total: 0, drafts: [] })).toBeNull();
    const max = Array.from({ length: MAX_DRAFTS_SHOWN }, (_, i) => d(i + 1));
    expect(publishableIds({ total: MAX_DRAFTS_SHOWN + 1, drafts: max })).toBeNull();
    expect(publishableIds({ total: 3, drafts: [d(1), d(2)] })).toBeNull();
    expect(publishableIds({ total: 21, drafts: [...max, d(99)] })).toBeNull();
    expect(publishableIds({ total: 2, drafts: [d(1), d(1)] })).toBeNull();
  });
});

describe("draft note 送出的結果", () => {
  it("全部送出：通知", () => {
    expect(publishMessage({ published: 2, total: 2 })).toEqual({ notice: "已送出 2 則 draft note" });
  });

  it("中途失敗：顯示 n／N 與原因，提示重新載入", () => {
    const m = publishMessage({ published: 1, total: 3, failed: "HTTP 502" });
    expect(m.notice).toBeUndefined();
    expect(m.error).toContain("已送出 1／3 則");
    expect(m.error).toContain("HTTP 502");
    expect(m.error).toContain("重新載入");
    expect(publishMessage({ published: 0, total: 1, failed: "x" }).error).toContain("已送出 0／1 則");
  });
});

describe("draft 的來源 (過時的審查意見)", () => {
  it("本任務進行中或已完成的不標；已結束、別的任務、來源不明的都標為可能過時", () => {
    expect(draftOrigin(d(1, 7), 7)).toBe("this");
    expect(staleDraft(d(1, 7), 7)).toBe(false);
    expect(originLabel(d(1, 7), 7)).toBeNull();
    expect(draftOrigin(d(1, 7, true), 7)).toBe("ended");
    expect(originLabel(d(1, 7, true), 7)).toBe("本任務已結束");
    expect(draftOrigin(d(1, 8), 7)).toBe("other");
    expect(originLabel(d(1, 8), 7)).toBe("任務 #8");
    expect(originLabel(d(1, 8, true), 7)).toBe("任務 #8 (已結束)");
    expect(draftOrigin(d(1), 7)).toBe("unknown");
    expect(originLabel(d(1), 7)).toBe("來源不明");
    for (const x of [d(1, 7, true), d(1, 8), d(1, 8, true), d(1)]) expect(staleDraft(x, 7)).toBe(true);
  });

  it("確認對話框的過時 draft：同來源的多則各有唯一的標籤 (React key 不重複)", () => {
    const stale = [d(2, 8, true), d(3, 8, true), d(4), d(5)];
    const labels = stale.map((x) => staleFactLabel(x, 7));
    expect(labels).toEqual(["任務 #8 (已結束) · draft 2", "任務 #8 (已結束) · draft 3", "來源不明 · draft 4", "來源不明 · draft 5"]);
    expect(new Set(labels).size).toBe(labels.length);
    expect(staleFactLabel(d(6, 7), 7)).toBe("draft 6");
  });

  it("只送出本任務的：清單完整時只取本任務的 id；沒有或清單不完整時不送", () => {
    expect(currentIds({ total: 3, drafts: [d(1, 7), d(2, 8, true), d(3)] }, 7)).toEqual([1]);
    expect(currentIds({ total: 2, drafts: [d(2, 8, true), d(3)] }, 7)).toBeNull();
    expect(currentIds({ total: 1, drafts: [d(1, 7, true)] }, 7)).toBeNull();
    expect(currentIds({ total: 4, drafts: [d(1, 7), d(2, 7)] }, 7)).toBeNull();
    // 全部送出仍包含過時的 (由確認對話框列出)
    expect(publishableIds({ total: 3, drafts: [d(1, 7), d(2, 8, true), d(3)] })).toEqual([1, 2, 3]);
  });
});
