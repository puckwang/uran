// 環境的機密檔案表單 (同 proto 的 env_secret_files.rs；要遮蔽哪些由 core 判斷)

import type { FileKey, SecretFileView } from "../api/types";
import { ABOUT_MAX } from "./envSecrets";

export const FILE_MAX = 64 * 1024;

const NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/;

/** 來源檔的名稱改成可以用的：`.env` → `app.env` (開頭不能是 `.`) */
export function suggestName(source: string): string {
  const name = source.replace(/[^A-Za-z0-9._-]+/g, "-");
  return (name.startsWith(".") ? `app${name}` : name.replace(/^[^A-Za-z0-9]+/, "")).slice(0, 64);
}

export interface FileForm {
  name: string;
  about: string;
  /** 選了檔案 */
  picked: boolean;
}

/** 有問題的欄位；`editing`：修改既有的 (不選檔案表示不換，內容不見時一定要選) */
export function checkFile(f: FileForm, list: readonly SecretFileView[], editing: SecretFileView | null): Partial<Record<"file" | "name" | "about", string>> {
  const out: Partial<Record<"file" | "name" | "about", string>> = {};
  if (!f.picked && !editing?.ready) out.file = "選一個檔案";
  if (!editing) {
    if (!NAME.test(f.name)) out.name = "英文字母或數字開頭，只能用英數字、.、_、-，最多 64 個字元";
    else if (list.some((s) => s.name.toLowerCase() === f.name.toLowerCase())) out.name = `已有 ${f.name}`;
  }
  if ([...f.about].length > ABOUT_MAX) out.about = `最多 ${ABOUT_MAX} 個字元`;
  return out;
}

export const sizeError = (bytes: number): string | null => (bytes === 0 ? "這是空的檔案" : bytes > FILE_MAX ? "檔案最大 64 KiB" : null);

/** 使用者改過的勾選：key → 要不要遮蔽 */
export type Choice = Readonly<Record<string, boolean>>;

export const isMasked = (k: FileKey, choice: Choice): boolean => !k.short && ((Object.hasOwn(choice, k.key) ? choice[k.key] : undefined) ?? k.masked);

/** 和預設不同的才送出 */
export function choices(keys: readonly FileKey[], choice: Choice): { mask: string[]; plain: string[] } {
  const changed = keys.filter((k) => !k.short && isMasked(k, choice) !== k.default);
  return { mask: changed.filter((k) => !k.default).map((k) => k.key), plain: changed.filter((k) => k.default).map((k) => k.key) };
}
