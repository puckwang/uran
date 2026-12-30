import { describe, expect, it } from "vitest";
import type { DbPairView } from "../src/api/types";
import { errorText } from "../src/lib/coreText";
import { dbFacts, mustChoose } from "../src/lib/dbPair";

const node = { primary: true, copying: false, size: 1024 * 1024, last_write: 1_000_000 };
const view: DbPairView = { enabled: true, state: "choose", peer: "vm", decides: true, here: node, there: node, lag: null, problem: null, hosts: [] };

describe("一主一備", () => {
  it("只有決定的那台、兩台都看得到時才列在待辦", () => {
    expect(mustChoose(view)).toBe(true);
    expect(mustChoose({ ...view, decides: false })).toBe(false);
    expect(mustChoose({ ...view, there: null })).toBe(false);
    expect(mustChoose({ ...view, state: "offline" })).toBe(false);
    expect(mustChoose(null)).toBe(false);
  });

  it("大小與最後寫入", () => {
    expect(dbFacts(node, 1_000_000 + 180_000)).toBe("1.0 MiB，最後寫入 3 分前");
    expect(dbFacts({ ...node, last_write: null })).toBe("1.0 MiB");
    expect(dbFacts({ ...node, size: null })).toBe("沒有在執行");
  });

  it("core 的訊息都有中文", () => {
    expect(errorText("this computer is aarch64 and vm is x86_64; both computers need the same CPU architecture")).toBe("CPU 架構不同，不能複製：manager 是 aarch64，vm 是 x86_64");
    expect(errorText("this computer has PostgreSQL 16 and vm has 17; update uran on both first")).toContain("vm 是 17");
    expect(errorText("the database of vm is not running: the database is disabled (uran db enable)")).toContain("vm 的資料庫沒有在執行：");
    expect(errorText("that database is already the primary")).toBe("已經是主庫了");
    expect(errorText("the copy is not complete yet")).toBe("還沒複製完，不能切換");
  });
});
