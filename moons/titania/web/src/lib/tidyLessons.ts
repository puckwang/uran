// 把檢討整理到 CLAUDE.md 的核准 (docs/improve.md「整理到 CLAUDE.md」)：core 寫的全文拆成移除的檢討與差異
// (格式見 core/src/commands/tidy_lessons.rs)

/** 請 Agent 整理的第一句 */
export const TIDY_PROMPT = "把我核准過的檢討整理到你的 CLAUDE.md：用 tidy_lessons 先讀再提出，合併重複的，其他內容不要動。";

export interface TidyHunk {
  /** 原本的第幾行 */
  line: number;
  old: string[];
  new: string[];
}

export interface TidyChange {
  lessons: string[];
  hunks: TidyHunk[];
}

/** 不合格式時為 null：顯示原文 */
export function parseTidy(text: string): TidyChange | null {
  const out: TidyChange = { lessons: [], hunks: [] };
  const lines = text.split("\n");
  if (lines.pop() !== "") return null;
  for (const l of lines) {
    const at = /^@@ ([0-9]+)$/.exec(l);
    const hunk = out.hunks.at(-1);
    if (at) out.hunks.push({ line: Number(at[1]), old: [], new: [] });
    else if (hunk === undefined && l.startsWith("* ")) out.lessons.push(l.slice(2));
    else if (hunk !== undefined && l.startsWith("-")) hunk.old.push(l.slice(1));
    else if (hunk !== undefined && l.startsWith("+")) hunk.new.push(l.slice(1));
    else return null;
  }
  return out.lessons.length === 0 ? null : out;
}
