import { describe, expect, it } from "vitest";

import type { MemoryNote } from "../src/api/types";
import { MEMORY_BYTES, memorySize, sizeText, sortNotes, tooLarge } from "../src/lib/agentMemory";

const note = (file: string, lines: number, bytes: number): MemoryNote => ({ file, lines, bytes, about: "", modified_ms: 0, sha256: "", readable: true, hits: [] });

describe("Agent 的記憶", () => {
  it("行數與 core 相同，大小是 UTF-8 的 byte", () => {
    expect(memorySize("")).toEqual({ lines: 0, bytes: 0 });
    expect(memorySize("a\nb\n")).toEqual({ lines: 2, bytes: 4 });
    expect(memorySize("記憶\n\nb")).toEqual({ lines: 3, bytes: 9 });
  });

  it("超過 200 行或 25 KiB 才算太大", () => {
    expect(tooLarge(memorySize("x\n".repeat(200)))).toBe(false);
    expect(tooLarge(memorySize("x\n".repeat(201)))).toBe(true);
    expect(tooLarge({ lines: 1, bytes: MEMORY_BYTES })).toBe(false);
    expect(tooLarge({ lines: 1, bytes: MEMORY_BYTES + 1 })).toBe(true);
  });

  it("索引寫上限；讀不到的只寫大小", () => {
    expect(sizeText("MEMORY.md", { lines: 12, bytes: 2048 })).toBe("12 / 200 行 · 2.0 KiB / 25 KiB");
    expect(sizeText("a.md", { lines: 12, bytes: 2048 })).toBe("12 行 · 2.0 KiB");
    expect(sizeText("a.md", { lines: 0, bytes: 300 * 1024 }, false)).toBe("300 KiB");
  });

  it("索引、太大的 (大的先)、其他依檔名", () => {
    const list = [note("b.md", 1, 1), note("big.md", 300, 9000), note("a.md", 2, 2), note("huge.md", 10, 90000), note("MEMORY.md", 1, 1)];
    expect(sortNotes(list).map((n) => n.file)).toEqual(["MEMORY.md", "huge.md", "big.md", "a.md", "b.md"]);
  });
});
