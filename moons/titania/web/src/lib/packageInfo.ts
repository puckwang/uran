// 審查套件時顯示的資料 (core 的 sca.rs)：要注意的事與欄位。內容由套件作者自己填，只當參考。

import type { PackageInfo } from "../api/types";
import { formatNumber } from "./format";

export interface PackageFacts {
  warnings: string[];
  fields: { label: string; value: string }[];
  /** 原始碼的網址與名稱；沒有時為 null */
  repo: { url: string; name: string; verified: boolean } | null;
}

const REPO = /^(github\.com|gitlab\.com|bitbucket\.org)\/([A-Za-z0-9_-][A-Za-z0-9._-]*\/[A-Za-z0-9_-][A-Za-z0-9._-]*)$/;

/** 幾天前 → 天、個月或年 */
export function daysAgo(days: number): string {
  if (days < 1) return "不到 1 天前";
  if (days < 60) return `${days} 天前`;
  if (days < 730) return `${Math.floor(days / 30)} 個月前`;
  return `${Math.floor(days / 365)} 年前`;
}

export function packageFacts(i: PackageInfo): PackageFacts {
  const warnings: string[] = [];
  if (i.malware !== null) warnings.push(`已知的惡意套件 (${i.malware})`);
  if (i.missing) warnings.push("registry 上找不到，可能是打錯名稱或私有套件");
  if (i.license_class === "agpl") warnings.push(`${i.license ?? "AGPL"} 授權：做成網路服務也可能要公開原始碼`);
  if (i.license_class === "gpl") warnings.push(`${i.license ?? "GPL"} 授權：散布程式時可能要公開原始碼`);
  if (i.vulns > 0) warnings.push(`最新版本有 ${i.vulns} 個已知漏洞`);
  if (i.fresh && i.version_days !== null) warnings.push(`最新版本${i.version_days < 1 ? "" : " "}${daysAgo(i.version_days)}才發佈`);
  if (i.unchecked === "private" || i.unchecked === "maybe_private") {
    const value = i.unchecked === "private" ? "設定為私有套件，沒有上網查" : "這類套件可能是私有的，沒有上網查；在設定填好「私有套件」後才會查";
    return { warnings, fields: [{ label: "套件資料", value }], repo: null };
  }
  const fields: PackageFacts["fields"] = [];
  const add = (label: string, value: string | null) => value !== null && fields.push({ label, value });
  add("授權", i.missing ? null : (i.license ?? "查不到"));
  add("下載", i.downloads === null ? null : `${i.downloads_monthly ? "每月 " : "共 "}${formatNumber(i.downloads)} 次`);
  add("Star", i.stars === null ? null : formatNumber(i.stars));
  add("第一次發佈", i.first_days === null ? null : daysAgo(i.first_days));
  add("最新版本", i.version === null ? null : i.version_days === null ? i.version : `${i.version} (${daysAgo(i.version_days)})`);
  add("安裝時執行", i.scripts.length === 0 ? null : i.scripts.join("\n"));
  add("沒查到", i.unchecked);
  const m = i.repo === null ? null : REPO.exec(i.repo);
  return { warnings, fields, repo: m ? { url: `https://${m[0]}`, name: m[2]!, verified: i.repo_verified } : null };
}
