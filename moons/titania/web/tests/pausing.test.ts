import { describe, expect, it } from "vitest";
import { partition } from "../src/lib/pausing";

describe("一起暫停與恢復", () => {
  it("混著選時各自只處理還沒暫停的、已暫停的", () => {
    const x = (label: string, paused: boolean) => ({ label, paused });
    expect(partition([x("a", false), x("b", true), x("c", false)])).toEqual({ active: [x("a", false), x("c", false)], paused: [x("b", true)] });
    expect(partition([])).toEqual({ active: [], paused: [] });
  });
});
