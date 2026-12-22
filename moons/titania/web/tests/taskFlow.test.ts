import { describe, expect, it } from "vitest";
import type { TaskView } from "../src/api/types";
import { humanCounts } from "../src/lib/taskList";

describe("流程列的要你處理", () => {
  it("提問與失敗分開算；失敗的只算最近 7 天", () => {
    const now = Date.parse("2026-12-22T00:00:00Z");
    const t = (x: Partial<TaskView>) => ({ id: 1, source: "user", status: "queued", updated: "2026-12-21T00:00:00Z", result: null, question: null, ...x }) as TaskView;
    const q = { id: 1, agent: "main", text: "?", asked: "" } as TaskView["question"];
    const human = "needs a human: 權限不足";
    expect(
      humanCounts(
        [
          t({ status: "claimed", question: q }),
          t({}),
          t({ status: "failed", result: human }),
          t({ status: "failed", result: human, updated: "2026-12-15T00:00:00Z" }),
          t({ status: "failed", result: human, updated: "2026-12-14T23:59:59Z" }),
          t({ status: "failed", result: "failed: timeout" }),
          t({ status: "cancelled", question: q }),
          t({ status: "failed", result: human, source: "repo" }),
        ],
        now,
      ),
    ).toEqual({ asking: 1, failed: 2 });
  });
});
