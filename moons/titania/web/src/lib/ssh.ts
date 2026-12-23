// 「加入 SSH 主機」的表單檢查 (同 proto 的 ssh.rs；最後由 core 決定)

import type { SshKeyView } from "../api/types";
import { checkName } from "./fields";
import { checkDomain, type Check } from "./validate";

export interface SshForm {
  user: string;
  host: string;
  port: string;
  name: string;
}

export const EMPTY_SSH: SshForm = { user: "", host: "", port: "22", name: "" };

/** `ssh-add -h` 把帳號當成 pattern：不收 `*`、`?`、`,`、`!` */
export function checkSshUser(s: string): Check {
  return /^[A-Za-z0-9._][A-Za-z0-9._-]{0,31}$/.test(s) ? null : "1 到 32 個字元：A-Z、a-z、0-9、. _ -，不以 - 開頭";
}

/** 主機欄位寫成 `主機:port` 時拆到兩個欄位。離開欄位或送出時才用：輸入到一半的 port 不拆 */
export function splitSshHost(f: SshForm): SshForm {
  const m = /^([^:]+):([0-9]{1,5})$/.exec(f.host.trim());
  return m ? { ...f, host: m[1] ?? "", port: m[2] ?? "" } : { ...f, host: f.host.trim() };
}

/** 有問題的欄位；全部正確時為空物件 */
export function checkSshForm(f: SshForm, keys: readonly SshKeyView[]): Partial<Record<keyof SshForm, string>> {
  const out: Partial<Record<keyof SshForm, string>> = {};
  const user = checkSshUser(f.user);
  if (user) out.user = user;
  const portOk = /^[1-9][0-9]{0,4}$/.test(f.port) && Number(f.port) <= 65535;
  if (!portOk) out.port = "1 到 65535";
  // port 有誤時以 22 檢查主機，兩個欄位的錯誤各自顯示
  const host = f.host === "" ? "請輸入主機" : checkDomain(`${f.host}:${portOk ? f.port : "22"}`);
  if (host) out.host = host;
  const name = checkName(f.name) ?? (keys.some((k) => k.name === f.name) ? `已有 ${f.name}` : null);
  if (name) out.name = name;
  return out;
}
