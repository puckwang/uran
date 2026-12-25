// 環境的「Secret」表單檢查 (同 proto 的 env_secrets.rs；系統在用的名稱由 core 判斷)

import type { EnvSecretView } from "../api/types";

export interface SecretForm {
  name: string;
  value: string;
  about: string;
}

export const EMPTY_SECRET: SecretForm = { name: "", value: "", about: "" };
export const ABOUT_MAX = 200;

/** 有問題的欄位；`editing`：修改既有的 (值留空表示不換) */
export function checkSecret(f: SecretForm, list: readonly EnvSecretView[], editing: boolean): Partial<Record<keyof SecretForm, string>> {
  const out: Partial<Record<keyof SecretForm, string>> = {};
  if (!editing) {
    if (!/^[A-Z][A-Z0-9_]{0,63}$/.test(f.name)) out.name = "大寫英文字母開頭，只能用 A-Z、0-9、_，最多 64 個字元";
    else if (list.some((s) => s.name === f.name)) out.name = `已有 ${f.name}`;
  }
  if (!(editing && f.value === "")) {
    if (f.value.length < 8) out.value = "至少 8 個字元，太短的值無法遮蔽";
    else if (!/^[\x21-\x7e]{8,4095}$/.test(f.value)) out.value = "一行，最多 4095 個英數字與符號，不含空白";
  }
  if ([...f.about].length > ABOUT_MAX) out.about = `最多 ${ABOUT_MAX} 個字元`;
  return out;
}

/** GitLab、GitHub 的 token：Agent 可以不經 uran 直接呼叫 API */
export const bypassesConnector = (f: Pick<SecretForm, "name" | "value">): boolean => /^(GITLAB|GITHUB|GH_)/.test(f.name) || /^(glpat-|gh[opsu]_|github_pat_)/.test(f.value);
