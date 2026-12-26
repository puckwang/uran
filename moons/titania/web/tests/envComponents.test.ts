import { describe, expect, it } from "vitest";
import { makeDefault, MAX_COMPONENTS, quickVersions, sameComponents, toggleComponent, componentLabel, validVersion, versionError } from "../src/lib/envComponents";

describe("環境元件", () => {
  it("版本：一到三段數字 (與 proto 相同)", () => {
    for (const ok of ["26", "3.14", "1.100.1", "0"]) expect(validVersion(ok), ok).toBe(true);
    for (const bad of ["", "latest", "26-alpine", "026", "1.2.3.4", "26.", ".26", "123456", "../26", "26 ", "２６", "26\n"]) expect(validVersion(bad), bad).toBe(false);
  });
  it("勾選的版本：Node.js 為最新與偶數主版本，其他為 x.y", () => {
    expect(quickVersions("node", ["27.0.1", "27", "26.3.0", "26", "25", "24", "x"])).toEqual(["27", "26", "24"]);
    expect(quickVersions("dotnet", ["10.0.405", "10.0", "10", "9.0", "8.0"])).toEqual(["10.0", "9.0", "8.0"]);
    expect(quickVersions("rust", ["1.100", "1.99", "1.98"], 2)).toEqual(["1.100", "1.99"]);
    // Playwright 的主版本 (跟著最新版) 排在最前面
    expect(quickVersions("playwright", ["1.66.1", "1.66", "1.65", "1"])).toEqual(["1", "1.66", "1.65"]);
  });
  it("勾選、取消、設為預設", () => {
    expect(toggleComponent(["node@26"], "node@24")).toEqual(["node@26", "node@24"]);
    expect(toggleComponent(["node@26", "node@24"], "node@26")).toEqual(["node@24"]);
    expect(makeDefault(["rust@1.100", "node@26", "python@3.14", "node@24"], "node@24")).toEqual(["rust@1.100", "node@24", "node@26", "python@3.14"]);
    expect(sameComponents(["a", "b"], ["b", "a"])).toBe(false);
    expect(componentLabel("dotnet@10.0")).toBe(".NET SDK 10.0");
  });
  it("輸入的版本", () => {
    expect(versionError(["node@26"], "node", "26")).toBe("已在清單");
    expect(versionError([], "node", "lts")).toMatch(/數字/);
    expect(versionError(Array.from({ length: MAX_COMPONENTS }, (_, i) => `node@${i}`), "rust", "1.100")).toMatch(/最多/);
    expect(versionError(["node@26"], "node", "24")).toBeNull();
  });
});
