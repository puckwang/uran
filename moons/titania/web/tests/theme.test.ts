import { describe, expect, it } from "vitest";
import { applyTheme, parseTheme, THEMES } from "../src/lib/theme";

describe("theme", () => {
  it("三種模式", () => {
    expect(THEMES.map((t) => t.value)).toEqual(["light", "dark", "system"]);
    expect(THEMES.map((t) => t.label)).toEqual(["淺色", "深色", "系統"]);
  });

  it("parseTheme：只接受原樣的 light、dark，其他一律為系統", () => {
    expect(parseTheme("light")).toBe("light");
    expect(parseTheme("dark")).toBe("dark");
    for (const bad of [null, "", "system", "Dark", "LIGHT", " dark", "dark ", "auto", "dark;x"]) {
      expect(parseTheme(bad), String(bad)).toBe("system");
    }
  });

  it("applyTheme：淺色、深色設定 data-theme，系統移除", () => {
    const attrs = new Map<string, string>();
    const el = {
      setAttribute: (k: string, v: string) => void attrs.set(k, v),
      removeAttribute: (k: string) => void attrs.delete(k),
    } as unknown as Element;
    applyTheme("dark", el);
    expect(attrs.get("data-theme")).toBe("dark");
    applyTheme("light", el);
    expect(attrs.get("data-theme")).toBe("light");
    applyTheme("system", el);
    expect(attrs.has("data-theme")).toBe(false);
  });
});
