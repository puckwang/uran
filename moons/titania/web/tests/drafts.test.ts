import { describe, expect, it } from "vitest";
import type { DraftView } from "../src/api/types";
import { MAX_DRAFTS_SHOWN, publishMessage, publishableIds } from "../src/lib/drafts";

const d = (id: number): DraftView => ({ id, note: "x", truncated: false, path: null, line: null, reply: false });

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
