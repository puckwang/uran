// 兩段文字逐行比較 (LCS)：檢視 Agent 修改 Claude 設定的提案時，標示前後不同的行

export interface DiffLine {
  text: string;
  /** 只在這一邊 (刪除或新增) */
  changed: boolean;
}

/** 行數上限：超過時不做 LCS，整段視為不同 (避免 O(n·m) 的大表) */
export const DIFF_MAX_LINES = 2000;

const lines = (s: string) => (s === "" ? [] : s.replace(/\n$/, "").split("\n"));

/** 前 (before) 與後 (after) 的每一行，標示是否只在該邊 */
export function lineDiff(before: string, after: string): { before: DiffLine[]; after: DiffLine[]; same: boolean } {
  const a = lines(before);
  const b = lines(after);
  if (a.length > DIFF_MAX_LINES || b.length > DIFF_MAX_LINES) {
    const same = before === after;
    return { before: a.map((text) => ({ text, changed: !same })), after: b.map((text) => ({ text, changed: !same })), same };
  }
  // lcs[i][j]：a[i..] 與 b[j..] 的最長共同子序列長度
  const lcs: Uint32Array[] = Array.from({ length: a.length + 1 }, () => new Uint32Array(b.length + 1));
  for (let i = a.length - 1; i >= 0; i--) {
    for (let j = b.length - 1; j >= 0; j--) {
      lcs[i]![j] = a[i] === b[j] ? lcs[i + 1]![j + 1]! + 1 : Math.max(lcs[i + 1]![j]!, lcs[i]![j + 1]!);
    }
  }
  const keepA = new Array<boolean>(a.length).fill(false);
  const keepB = new Array<boolean>(b.length).fill(false);
  let i = 0;
  let j = 0;
  while (i < a.length && j < b.length) {
    if (a[i] === b[j]) {
      keepA[i++] = true;
      keepB[j++] = true;
    } else if (lcs[i + 1]![j]! >= lcs[i]![j + 1]!) i++;
    else j++;
  }
  return {
    before: a.map((text, k) => ({ text, changed: !keepA[k] })),
    after: b.map((text, k) => ({ text, changed: !keepB[k] })),
    same: keepA.every(Boolean) && keepB.every(Boolean),
  };
}

/** settings.json 中提到高風險欄位 (`"hooks"` 等) 的行 */
export function mentionsField(line: string, fields: readonly string[]): boolean {
  return fields.some((f) => f !== "" && line.includes(`"${f}"`));
}

export interface HunkLine {
  sign: "+" | "-" | " ";
  text: string;
}

/** 一處修改：刪除與新增的行依序排在一起；`before` 為 null 時整段都是新增 */
export function unified(before: string | null, after: string): HunkLine[] {
  if (before === null) return lines(after).map((text) => ({ sign: "+", text }));
  const d = lineDiff(before, after);
  const out: HunkLine[] = [];
  let j = 0;
  const added = () => {
    while (j < d.after.length && d.after[j]!.changed) out.push({ sign: "+", text: d.after[j++]!.text });
  };
  for (const l of d.before) {
    if (l.changed) {
      out.push({ sign: "-", text: l.text });
      continue;
    }
    added();
    out.push({ sign: " ", text: l.text });
    j++;
  }
  added();
  return out;
}
