// 訊息中的 `/名稱` (docs/web/chats.md「/ 指令」)：任何位置都算。哪些算要與 core 的 `commands/slash.rs` 一致
// (樣本共用 tests/fixtures/slash_mentions.json)。純函式。

import type { SlashCommand } from "../api/types";

// `/` 前面、名稱後面可以是空白、括號、引號、標點與中文；其他是路徑、網址、日期或分數的一部分
const BEFORE = "(?<![^\\s(\\[{\"',;!?\\u0080-\\uffff])";
const NAMED = new RegExp(`${BEFORE}/([\\w.:-]+)(?=$|[\\s)\\]}"',;!?\\u0080-\\uffff])`, "g");
const TYPING = new RegExp(`${BEFORE}/([\\w.:-]*)$`);
/** 整段是程式碼的不算：換成等長的 ` */
const withoutCode = (text: string): string => text.replace(/```[\s\S]*?(?:```|$)|`[^`\n]*`/g, (c) => "`".repeat(c.length));

/** 可能有 `/名稱`：才需要讀清單 */
export const mayName = (text: string): boolean => withoutCode(text).search(NAMED) >= 0;

const known = (commands: readonly SlashCommand[], name: string) => commands.find((c) => c.name === name);
/** 接在中文後面的 `/`：前面連著的字裡已經有 `/` 時是路徑 (`docs/設計/review`) */
const inPath = (before: string): boolean => before.split(/[^\p{L}\p{N}_\-.~/:@]/u).at(-1)!.includes("/");

/** 清單上的 `/名稱` 與位置 */
function named(text: string, commands: readonly SlashCommand[]): { at: number; end: number; c: SlashCommand }[] {
  const plain = withoutCode(text);
  const out: { at: number; end: number; c: SlashCommand }[] = [];
  for (const m of plain.matchAll(NAMED)) {
    // 前一個 Skill 的 `/` 不算 (`用/review和/concise`)
    if (inPath(plain.slice(out.at(-1)?.end ?? 0, m.index))) continue;
    let name = m[1]!;
    // 句尾的標點不是名稱的一部分
    while (!known(commands, name) && /[.:_-]$/.test(name)) name = name.slice(0, -1);
    const c = known(commands, name);
    if (c !== undefined) out.push({ at: m.index, end: m.index + name.length + 1, c });
  }
  return out;
}

/** 游標前正在打的 `/…`；不是在打時為 null。`from`：`/` 的位置 */
export function typingSlash(text: string, caret: number, commands: readonly SlashCommand[] = []): { from: number; word: string } | null {
  // 游標在名稱中間：不列
  if (/^[\w.:/-]/.test(text.slice(caret))) return null;
  const before = withoutCode(text.slice(0, caret));
  const m = TYPING.exec(before);
  if (m === null) return null;
  // 「和/或」：中文後面要打了名稱才列
  if (m[1] === "" && m.index > 0 && !/\s/.test(text[m.index - 1]!)) return null;
  const last = named(text.slice(0, m.index), commands).at(-1)?.end ?? 0;
  return inPath(before.slice(last, m.index)) ? null : { from: m.index, word: m[1]! };
}

/** 選了之後的文字與游標 (名稱後的空格之後) */
export function insertSlash(text: string, from: number, caret: number, name: string): { text: string; caret: number } {
  const rest = text.slice(caret);
  const head = `${text.slice(0, from)}/${name} `;
  return { text: head + (rest.startsWith(" ") ? rest.slice(1) : rest), caret: head.length };
}

/**
 * 正在打的字列出的 Skill 與指令：名稱開頭相同的在前。`start`：在訊息的開頭。
 * 其他位置只列開頭 (或 plugin 的 `:` 之後) 相同的，Enter 才不會把 `看 /api` 換成 `/claude-api`
 */
export function commandChoices(word: string, start: boolean, commands: readonly SlashCommand[]): SlashCommand[] {
  const w = word.toLowerCase();
  const at = (c: SlashCommand) => c.name.toLowerCase().indexOf(w);
  const fits = (c: SlashCommand) => (start ? at(c) >= 0 : !c.start_only && `:${c.name.toLowerCase()}`.includes(`:${w}`));
  return commands.filter(fits).sort((a, b) => Number(at(a) > 0) - Number(at(b) > 0));
}

export type SlashPart = string | { skill: string };

/** 文字切成一般文字與會用到的 Skill (`/名稱`) */
export function slashParts(text: string, commands: readonly SlashCommand[]): SlashPart[] {
  const hits = named(text, commands);
  // 只在開頭有效的：後面接空白才是指令，其他的都是它的參數
  const first = hits[0];
  const alone = first !== undefined && first.at === 0 && first.c.start_only === true && /^(?:\s|$)/.test(text.slice(first.end));
  const out: SlashPart[] = [];
  let last = 0;
  for (const h of alone ? [first] : hits.filter((x) => !x.c.start_only)) {
    if (h.at > last) out.push(text.slice(last, h.at));
    out.push({ skill: text.slice(h.at, h.end) });
    last = h.end;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}
