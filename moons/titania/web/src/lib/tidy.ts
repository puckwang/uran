// 編輯器的格式整理 (不引入套件)：JSON 以 2 個空白縮排；Markdown 只做不改變內文的基本整理

/**
 * JSON：解析後以 2 個空白縮排、檔尾一個換行；不是 JSON 時回錯誤 (不改內容)。
 * 整理會改變內容時也拒絕 (不改內容)：重複的 key (JSON.parse 只留最後一個)、數字無法精確表示 (超過 2^53 的整數等)
 */
export function formatJson(text: string): { text: string } | { error: string } {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return { error: "不是合法的 JSON，無法整理格式" };
  }
  const lossy = jsonLossy(text);
  if (lossy) return { error: `${lossy}，整理格式會改變內容，不整理` };
  return { text: `${JSON.stringify(value, null, 2)}\n` };
}

/** 數字 → 有效位數與指數 (`123e-1`)；0 為 `0` */
function digitsOf(num: string): string {
  const m = /^-?(\d*)(?:\.(\d*))?(?:[eE]([+-]?\d+))?$/.exec(num);
  if (!m) return num;
  const int = m[1] ?? "";
  const frac = m[2] ?? "";
  let digits = int + frac;
  let exp = Number(m[3] ?? 0) - frac.length;
  const lead = /^0*/.exec(digits)![0].length;
  digits = digits.slice(lead);
  if (digits === "") return "0";
  const trail = /0*$/.exec(digits)![0].length;
  digits = digits.slice(0, digits.length - trail);
  exp += trail;
  return `${num.startsWith("-") ? "-" : ""}${digits}e${exp}`;
}

/**
 * 解析後再輸出會改變內容的地方 (已確認是合法的 JSON)：重複的 key、數字的值變了 (精度)。沒有時回 null
 */
export function jsonLossy(text: string): string | null {
  let i = 0;
  const ws = () => {
    while (i < text.length && " \t\n\r".includes(text[i]!)) i++;
  };
  const str = (): string => {
    const start = i;
    i++;
    while (i < text.length && text[i] !== '"') i += text[i] === "\\" ? 2 : 1;
    i++;
    return JSON.parse(text.slice(start, i)) as string;
  };
  const value = (): string | null => {
    ws();
    const c = text[i];
    if (c === "{") {
      i++;
      const keys = new Set<string>();
      ws();
      if (text[i] === "}") {
        i++;
        return null;
      }
      for (;;) {
        ws();
        const k = str();
        if (keys.has(k)) return `key "${k}" 重複`;
        keys.add(k);
        ws();
        i++; // :
        const e = value();
        if (e) return e;
        ws();
        if (text[i++] === "}") return null;
      }
    }
    if (c === "[") {
      i++;
      ws();
      if (text[i] === "]") {
        i++;
        return null;
      }
      for (;;) {
        const e = value();
        if (e) return e;
        ws();
        if (text[i++] === "]") return null;
      }
    }
    if (c === '"') {
      str();
      return null;
    }
    const m = /^-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/.exec(text.slice(i, i + 400));
    if (m) {
      i += m[0].length;
      const n = Number(m[0]);
      // 輸出的是最短的表示法：有效位數或指數不同就是值變了；-0 輸出為 0 (正負號不見)
      if (!Number.isFinite(n) || Object.is(n, -0) || digitsOf(String(n)).replace(/^-/, "") !== digitsOf(m[0]).replace(/^-/, "")) return `數字 ${m[0].slice(0, 40)} 無法精確表示`;
      return null;
    }
    // true、false、null
    i += text.startsWith("true", i) || text.startsWith("null", i) ? 4 : 5;
    return null;
  };
  return value();
}

/** fenced code block 的開頭：縮排 0–3 格；清單內 (縮排 4 格以上，或緊接在清單項目之後) 的也保護，但前面不補空行 */
const FENCE = /^[ \t]*(`{3,}|~{3,})/;
const FENCE_TOP = /^ {0,3}(`{3,}|~{3,})/;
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
      // 清單項目內 (縮排、前一行是清單或其延續) 的 fence 前不補空行：補了清單會變成鬆散的 (<p>)
      const inList = /^\s/.test(line) && prev !== "" && (LIST.test(prev) || /^\s/.test(prev));
      if (FENCE_TOP.test(line) && !inList) blankBefore();
      // code block 內不動：開頭這一行也保留原樣 (含行尾空白)
      out.push(raw);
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

/**
 * 輸入中的 JSON 檢查：空白不算錯 (送出時另外檢查)；錯誤時回「第 N 行：原因」。
 * 行號由錯誤訊息的 `position N` 算出 (瀏覽器的訊息沒有位置時只回原因)。
 */
export function jsonError(text: string): string | null {
  if (text.trim() === "") return null;
  try {
    JSON.parse(text);
    return null;
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    const m = /position (\d+)/.exec(msg);
    if (!m) return `JSON 格式錯誤：${msg}`;
    const pos = Math.min(Number(m[1]), text.length);
    const line = text.slice(0, pos).split("\n").length;
    return `JSON 格式錯誤 (第 ${line} 行)`;
  }
}
