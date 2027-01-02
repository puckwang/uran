// Agent 頁的「記憶」：Claude Code 自己記的檔案，哪些太大、怎麼排

import type { MemoryNote } from "../api/types";
import { formatBytes } from "./usage";

/** Claude Code 開始 session 時只載入 MEMORY.md 的前面這些 (core 的 memories.rs 相同)；其他檔案沒有上限，以同一個標準提醒 */
export const MEMORY_LINES = 200;
export const MEMORY_BYTES = 25 * 1024;
/** 在這裡能存的大小 (proto 的 MAX_DOCUMENT) */
export const MEMORY_SAVE_MAX = 64 * 1024;
export const MEMORY_INDEX = "MEMORY.md";

export interface MemorySize {
  lines: number;
  bytes: number;
}

/** 同 Rust 的 `str::lines`：結尾的換行不算一行 */
export function memorySize(text: string): MemorySize {
  const lines = text === "" ? 0 : text.split("\n").length - (text.endsWith("\n") ? 1 : 0);
  return { lines, bytes: new TextEncoder().encode(text).length };
}

export const tooLarge = (s: MemorySize): boolean => s.lines > MEMORY_LINES || s.bytes > MEMORY_BYTES;

/** 請 Agent 整理太大的檔案的第一句 (記憶已先備份) */
export function tidyMemoryPrompt(files: readonly string[]): string {
  return [
    `整理你的記憶 (Claude Code 的 memory 資料夾)，這些檔案太大：${files.join("、")}`,
    `1. 每個檔案縮到 ${MEMORY_LINES} 行、${MEMORY_BYTES / 1024} KiB 以內，留一點空間`,
    "2. MEMORY.md 只當目錄，超過的部分不會載入：每個主題一行並連到檔案，細節搬到主題檔",
    "3. 合併重複的，刪掉過時的；太大的主題檔拆開或縮短。不確定還有沒有用的留著",
    "4. 每個檔案都要在 MEMORY.md 有一行，連結都要對得到",
    "只改 memory 資料夾裡的檔案。做完告訴我刪了什麼、搬了什麼。",
  ].join("\n");
}

/** 大小；索引另外寫上限。讀不到行數時只寫大小 */
export function sizeText(file: string, s: MemorySize, readable = true): string {
  if (!readable) return formatBytes(s.bytes);
  const index = file === MEMORY_INDEX;
  return `${s.lines}${index ? ` / ${MEMORY_LINES}` : ""} 行 · ${formatBytes(s.bytes)}${index ? ` / ${MEMORY_BYTES / 1024} KiB` : ""}`;
}

/** 索引在最前面，接著是太大的 (大的先)，其他依檔名 */
export function sortNotes(list: readonly MemoryNote[]): MemoryNote[] {
  const rank = (n: MemoryNote) => (n.file === MEMORY_INDEX ? 0 : tooLarge(n) ? 1 : 2);
  return [...list].sort((a, b) => rank(a) - rank(b) || (rank(a) === 1 ? b.bytes - a.bytes : 0) || a.file.localeCompare(b.file));
}
