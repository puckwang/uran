// 編輯器的格式整理 (不引入套件)：JSON 以 2 個空白縮排；Markdown 只做不改變內文的基本整理

/** JSON：解析後以 2 個空白縮排、檔尾一個換行；不是 JSON 時回錯誤 (不改內容) */
export function formatJson(text: string): { text: string } | { error: string } {
  try {
    return { text: `${JSON.stringify(JSON.parse(text), null, 2)}\n` };
  } catch {
    return { error: "不是合法的 JSON，無法整理格式" };
  }
}

const FENCE = /^ {0,3}(`{3,}|~{3,})/;
const HEADING = /^ {0,3}#{1,6}(\s|$)/;
const LIST = /^ {0,3}([-*+]|\d{1,9}[.)])(\s|$)/;

/**
 * Markdown 的基本整理 (fenced code block 內不動)：
 * 統一換行為 LF、去行尾空白 (後面接著文字的 2 個以上空白保留為硬換行 `  `)、連續空行壓成一行、
 * 標題前後與清單、code block 開始前補空行、去掉開頭與結尾的空行、檔尾一個換行
 */
export function formatMarkdown(text: string): string {
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  const out: string[] = [];
  let fence: string | null = null;
  let afterHeading = false;
  const blankBefore = () => {
    if (out.length > 0 && out[out.length - 1] !== "") out.push("");
  };
  lines.forEach((raw, i) => {
    if (fence !== null) {
      out.push(raw);
      const m = FENCE.exec(raw);
      if (m && m[1]![0] === fence[0] && m[1]!.length >= fence.length && raw.trim() === m[1]) fence = null;
      return;
    }
    const nextHasText = (lines[i + 1] ?? "").trim() !== "";
    const hardBreak = / {2,}$/.test(raw) && raw.trim() !== "" && nextHasText;
    const line = raw.replace(/[ \t]+$/, "") + (hardBreak ? "  " : "");
    if (line === "") {
      if (out.length > 0 && out[out.length - 1] !== "") out.push("");
      afterHeading = false;
      return;
    }
    if (afterHeading) blankBefore();
    afterHeading = false;
    const prev = out[out.length - 1] ?? "";
    const m = FENCE.exec(line);
    if (m) {
      blankBefore();
      out.push(line);
      fence = m[1]!;
      return;
    }
    if (HEADING.test(line)) {
      blankBefore();
      out.push(line);
      afterHeading = true;
      return;
    }
    // 清單接在段落之後：補空行 (前一行是清單項目或縮排的延續時不補)
    if (LIST.test(line) && prev !== "" && !LIST.test(prev) && !/^\s/.test(prev)) blankBefore();
    out.push(line);
  });
  while (out.length > 0 && out[out.length - 1] === "") out.pop();
  return out.length === 0 ? "" : `${out.join("\n")}\n`;
}

export type EditorKind = "markdown" | "json" | "text";

/** 依類型整理格式；`text` (例如 shell 腳本) 不整理 */
export function formatText(kind: EditorKind, text: string): { text: string } | { error: string } {
  if (kind === "json") return formatJson(text);
  if (kind === "markdown") return { text: formatMarkdown(text) };
  return { text };
}
