import { describe, expect, it } from "vitest";
import type { PackageInfo } from "../src/api/types";
import { daysAgo, packageFacts } from "../src/lib/packageInfo";

const INFO: PackageInfo = {
  version: "1.2.3",
  missing: false,
  license: "MIT",
  license_class: "ok",
  downloads: 1234567,
  downloads_monthly: true,
  stars: 1280,
  repo: "github.com/o/r",
  repo_verified: false,
  first_days: 800,
  version_days: 90,
  fresh: false,
  scripts: [],
  malware: null,
  vulns: 0,
  unchecked: null,
};

describe("套件資料", () => {
  it("沒問題的套件只有欄位", () => {
    expect(packageFacts(INFO)).toEqual({
      warnings: [],
      fields: [
        { label: "授權", value: "MIT" },
        { label: "下載", value: "每月 1,234,567 次" },
        { label: "Star", value: "1,280" },
        { label: "第一次發佈", value: "2 年前" },
        { label: "最新版本", value: "1.2.3 (3 個月前)" },
      ],
      repo: { url: "https://github.com/o/r", name: "o/r", verified: false },
    });
  });

  it("惡意、AGPL、GPL、漏洞、剛發佈是警告", () => {
    const w = (over: Partial<PackageInfo>) => packageFacts({ ...INFO, ...over }).warnings;
    expect(w({ malware: "MAL-1", license_class: "agpl", license: "AGPL-3.0-only", vulns: 2, fresh: true, version_days: 0 })).toEqual([
      "已知的惡意套件 (MAL-1)",
      "AGPL-3.0-only 授權：做成網路服務也可能要公開原始碼",
      "最新版本有 2 個已知漏洞",
      "最新版本不到 1 天前才發佈",
    ]);
    expect(w({ license_class: "gpl", license: null })).toEqual(["GPL 授權：散布程式時可能要公開原始碼"]);
    expect(w({ missing: true })[0]).toContain("找不到");
  });

  it("查不到的寫出來，不當成沒問題；私有的不列其他欄位", () => {
    const none = packageFacts({ ...INFO, license: null, license_class: "unknown", downloads: null, stars: null, repo: null, first_days: null, version_days: null, unchecked: "api.deps.dev: timed out" });
    expect(none.fields).toEqual([
      { label: "授權", value: "查不到" },
      { label: "最新版本", value: "1.2.3" },
      { label: "沒查到", value: "api.deps.dev: timed out" },
    ]);
    expect(packageFacts({ ...INFO, unchecked: "private" }).fields).toHaveLength(1);
  });

  it("原始碼的網址只收固定的形狀", () => {
    for (const repo of ["evil.example/o/r", "github.com/o", "github.com/o/r/x", "github.com/../r", "github.com/o/r?x", "javascript:alert(1)", "github.com/o/r\n"]) expect(packageFacts({ ...INFO, repo }).repo, repo).toBeNull();
  });

  it("多久以前", () => {
    expect([0, 1, 59, 60, 729, 730].map(daysAgo)).toEqual(["不到 1 天前", "1 天前", "59 天前", "2 個月前", "24 個月前", "2 年前"]);
  });
});
