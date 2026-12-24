// 顯示來自伺服器的文字：控制字元 (換行除外)、bidi 控制字元、零寬字元換成可見的 �。
// 規則與 moons/titania/proto/src/text.rs 的 check_text 相同 (Rust 的 char::is_control 即 Unicode Cc)。

export const REPLACEMENT = "�";

/** Cc：U+0000–001F、U+007F–009F */
const CONTROL = "\\u0000-\\u001F\\u007F-\\u009F";
/** U+202A–202E、U+2066–2069、U+200E、U+200F、U+061C */
const BIDI = "\\u202A-\\u202E\\u2066-\\u2069\\u200E\\u200F\\u061C";
/** U+200B–200D、U+2060、U+FEFF */
const ZERO_WIDTH = "\\u200B-\\u200D\\u2060\\uFEFF";

/** 其他看不見的字元：U+00AD、U+034F、U+115F、U+1160、U+180E、U+2028、U+2029、U+2061–2064、U+3164、U+FFA0、tag 字元 U+E0000–E007F */
const INVISIBLE = "\\u00AD\\u034F\\u115F\\u1160\\u180E\\u2028\\u2029\\u2061-\\u2064\\u3164\\uFFA0\\u{E0000}-\\u{E007F}";

const UNSAFE = new RegExp(`[${CONTROL}${BIDI}${ZERO_WIDTH}${INVISIBLE}]`, "gu");

/** 控制、bidi、零寬與其他看不見的字元換成 `_` (檔名用) */
export const unsafeToUnderscore = (s: string): string => s.replace(/[\n\t]/g, "_").replace(UNSAFE, "_");

export function isControl(c: string): boolean {
  return new RegExp(`^[${CONTROL}]$`).test(c);
}
export function isBidi(c: string): boolean {
  return new RegExp(`^[${BIDI}]$`).test(c);
}
export function isZeroWidth(c: string): boolean {
  return new RegExp(`^[${ZERO_WIDTH}]$`).test(c);
}
export function isInvisible(c: string): boolean {
  return new RegExp(`^[${INVISIBLE}]$`, "u").test(c);
}

/** 換成可見字元後的純文字；保留 `\n`。null/undefined 顯示為空字串。 */
export function clean(value: unknown): string {
  if (value === null || value === undefined) return "";
  return String(value).replace(UNSAFE, (c) => (c === "\n" ? c : REPLACEMENT));
}
