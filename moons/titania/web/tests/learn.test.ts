import { describe, expect, it } from "vitest";
import type { LearnCandidate } from "../src/api/types";
import { ecoLabel, filterCandidates, headerState, hiddenPicked, isRisky, LEARN_APPLY_MAX, learnKey, learnNotice, overApplyLimit, pickedPackages, toggleVisible } from "../src/lib/learn";

const c = (ecosystem: LearnCandidate["ecosystem"], name: string, similar_to: string | null = null): LearnCandidate => ({
  ecosystem,
  name,
  versions: [],
  count: 1,
  first_ms: null,
  last_ms: null,
  clients: [],
  similar_to,
});

const LIST = [c("npm", "loose-envify"), c("npm", "lodahs", "lodash"), c("nuget", "Newtonsoft.Json"), c("pypi", "requests-oauthlib"), c("pypi", "reqeusts", "requests")];
const keys = (...names: string[]) => new Set(LIST.filter((x) => names.includes(x.name)).map(learnKey));

describe("learn", () => {
  it("ecoLabel 與 key", () => {
    expect(ecoLabel("npm")).toBe("npm");
    expect(ecoLabel("nuget")).toBe("NuGet");
    expect(ecoLabel("pypi")).toBe("PyPI");
    expect(ecoLabel("cargo")).toBe("cargo");
    expect(ecoLabel("toString")).toBe("toString");
    expect(learnKey({ ecosystem: "npm", name: "a" })).toBe("npm\u0000a");
    expect(learnKey({ ecosystem: "npm", name: "a" })).not.toBe(learnKey({ ecosystem: "pypi", name: "a" }));
  });

  it("learnNotice：報表截斷與略過的名稱要提示", () => {
    expect(learnNotice({ truncated: false, skipped: [] })).toBeNull();
    expect(learnNotice({ truncated: true, skipped: [] })).toContain("可能有套件沒有列出");
    expect(learnNotice({ truncated: false, skipped: ['npm "evil*"'] })).toBe('略過名稱不合法的：npm "evil*"');
    expect(learnNotice({ truncated: true, skipped: ["npm a"] })).toContain("npm a");
  });

  it("isRisky：similar_to 非空", () => {
    expect(isRisky(c("npm", "a"))).toBe(false);
    expect(isRisky(c("npm", "a", ""))).toBe(false);
    expect(isRisky(c("npm", "a", "b"))).toBe(true);
  });

  it("filterCandidates：生態系完全相等、名稱不分大小寫", () => {
    expect(filterCandidates(LIST, { eco: "all", q: "" }).length).toBe(5);
    expect(filterCandidates(LIST, { eco: "pypi", q: "" }).map((x) => x.name)).toEqual(["requests-oauthlib", "reqeusts"]);
    expect(filterCandidates(LIST, { eco: "all", q: " NEWTON " }).map((x) => x.name)).toEqual(["Newtonsoft.Json"]);
    expect(filterCandidates(LIST, { eco: "npm", q: "req" })).toEqual([]);
  });

  it("toggleVisible：全選略過 typosquat，再按取消畫面上的列，畫面外保留", () => {
    const first = toggleVisible(LIST, new Set());
    expect(first).toEqual(keys("loose-envify", "Newtonsoft.Json", "requests-oauthlib"));
    expect(headerState(LIST, first)).toEqual({ checked: true, indeterminate: false, disabled: false });
    expect(toggleVisible(LIST, first)).toEqual(new Set());
    // 已勾 typosquat 也一起取消
    const withRisk = new Set([...first, ...keys("lodahs")]);
    expect(toggleVisible(LIST, withRisk)).toEqual(new Set());
    // 篩選後：只動畫面上的列
    const pypi = filterCandidates(LIST, { eco: "pypi", q: "" });
    const kept = keys("loose-envify");
    expect(toggleVisible(pypi, kept)).toEqual(keys("loose-envify", "requests-oauthlib"));
    expect(toggleVisible(pypi, keys("loose-envify", "requests-oauthlib"))).toEqual(kept);
  });

  it("headerState：none、indeterminate、checked、disabled", () => {
    expect(headerState(LIST, new Set())).toEqual({ checked: false, indeterminate: false, disabled: false });
    expect(headerState(LIST, keys("loose-envify"))).toEqual({ checked: false, indeterminate: true, disabled: false });
    // 只勾 typosquat 也是部分
    expect(headerState(LIST, keys("lodahs"))).toEqual({ checked: false, indeterminate: true, disabled: false });
    expect(headerState([], new Set())).toEqual({ checked: false, indeterminate: false, disabled: true });
    const risky = LIST.filter(isRisky).slice(0, 1);
    expect(headerState(risky, new Set())).toEqual({ checked: false, indeterminate: false, disabled: true });
    expect(headerState(risky, keys("lodahs"))).toEqual({ checked: true, indeterminate: false, disabled: true });
  });

  it("pickedPackages 依清單順序、只含生態系與名稱；hiddenPicked", () => {
    const sel = keys("reqeusts", "loose-envify");
    expect(pickedPackages(LIST, sel)).toEqual([
      { ecosystem: "npm", name: "loose-envify" },
      { ecosystem: "pypi", name: "reqeusts" },
    ]);
    expect(pickedPackages(LIST, new Set(["npm\u0000gone"]))).toEqual([]);
    expect(hiddenPicked(LIST, filterCandidates(LIST, { eco: "pypi", q: "" }), sel)).toBe(1);
    expect(hiddenPicked(LIST, LIST, sel)).toBe(0);
  });
});

describe("一次加入的上限", () => {
  it("超過 500 才算超過 (proto 的 LEARN_APPLY_MAX)", () => {
    expect(LEARN_APPLY_MAX).toBe(500);
    expect([0, 499, 500, 501].map(overApplyLimit)).toEqual([false, false, false, true]);
  });
});
