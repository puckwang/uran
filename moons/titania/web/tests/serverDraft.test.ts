import { describe, expect, it } from "vitest";
import { conflicts, rebase, stored } from "../src/lib/serverDraft";
import { NEW_ENV, type EnvDraft } from "../src/pages/Environments";

const base = { a: "1", b: "2" };

describe("會在別處改變的內容的草稿", () => {
  it("沒改過的欄位跟著伺服器，改過的保留；內容沒變時回同一個物件", () => {
    const s = { base, draft: { a: "我改的", b: "2" } };
    expect(rebase(s, { ...base })).toBe(s);
    const next = rebase(s, { a: "1", b: "別人改的" });
    expect(next).toEqual({ base: { a: "1", b: "別人改的" }, draft: { a: "我改的", b: "別人改的" } });
    expect(conflicts(next, { a: "1", b: "別人改的" })).toEqual([]);
  });

  it("同一個欄位兩邊都改過：列為衝突；改成相同或改回起點後消失", () => {
    const s = { base, draft: { a: "我改的", b: "2" } };
    const server = { a: "別人改的", b: "2" };
    expect(rebase(s, server)).toBe(s);
    expect(conflicts(s, server)).toEqual(["a"]);
    const same = rebase({ base, draft: { a: "別人改的", b: "2" } }, server);
    expect(conflicts(same, server)).toEqual([]);
    expect(same.base).toEqual(server);
    expect(rebase({ base, draft: base }, server).draft).toEqual(server);
  });

  it("存好之後：採用存進去的內容，送出後又改的保留而且不算衝突", () => {
    const sent = { a: "x\n\n", b: "2" };
    const saved = { a: "x", b: "2" };
    expect(stored({ base, draft: sent }, sent, saved)).toEqual({ base: saved, draft: saved });
    const s = stored({ base, draft: { a: "x\n\n接著打", b: "2" } }, sent, saved);
    expect(s.draft.a).toBe("x\n\n接著打");
    expect(conflicts(rebase(s, saved), saved)).toEqual([]);
  });

  it("環境設定的每個欄位都保留修改", () => {
    for (const k of Object.keys(NEW_ENV) as (keyof EnvDraft)[]) {
      const s = { base: NEW_ENV, draft: { ...NEW_ENV, [k]: "改過" } };
      const server = { ...NEW_ENV, npm: "left-pad", domains: "a.example.com" };
      expect(rebase(s, server).draft[k], k).toBe("改過");
    }
  });
});
