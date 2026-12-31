import { describe, expect, it } from "vitest";
import { BATCH, batches, canAsk } from "../src/lib/filesThere";
import chatsRs from "../../proto/src/chats.rs?raw";

describe("檔案還在不在：分批詢問", () => {
  const some = (n: number, chat: string, host: string | null = null) => Array.from({ length: n }, (_, i) => ({ host, chat, path: `${i}` }));
  it("同一台的同一段對話一批，超過上限再分；不混在一起，也不遺漏", () => {
    const list = [...some(BATCH + 1, "a"), ...some(2, "b"), ...some(3, "a", "vm")];
    const out = batches(list);
    expect(out.map((b) => b.length)).toEqual([BATCH, 1, 2, 3]);
    for (const b of out) expect(new Set(b.map((x) => `${x.host} ${x.chat}`)).size).toBe(1);
    expect(out.flat()).toHaveLength(list.length);
    expect(batches([])).toEqual([]);
  });
  it("core 不收的路徑不問：一個不合格會讓整批都查不到", () => {
    for (const ok of ["src/a.ts", "/tmp/報表.md", "caf\u00e9.md"]) expect(canAsk(ok), ok).toBe(true);
    for (const bad of ["cafe\u0301.md", "a\u3164.md", "a\u200b.md", "a\u202e.md", "a\nb", "a\tb"]) expect(canAsk(bad), JSON.stringify(bad)).toBe(false);
  });
  it("上限與 core 相同", () => {
    expect(chatsRs).toContain(`MAX_CHECK: usize = ${BATCH};`);
  });
});
