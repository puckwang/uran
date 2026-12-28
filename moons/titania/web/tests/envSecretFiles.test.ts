import { describe, expect, it } from "vitest";
import type { FileKey } from "../src/api/types";
import { errorText } from "../src/lib/coreText";
import { checkFile, choices, FILE_MAX, isMasked, sizeError, suggestName } from "../src/lib/envSecretFiles";
import { moveWidens } from "../src/lib/environments";

const key = (name: string, over: Partial<FileKey> = {}): FileKey => ({ key: name, default: true, masked: true, short: false, ...over });
const have = [{ name: "app.env", about: "", bytes: 1, ready: true }];

describe("環境的機密檔案", () => {
  it("來源檔的名稱改成可以用的", () => {
    for (const [from, to] of [[".env", "app.env"], [".env.local", "app.env.local"], ["key.pem", "key.pem"], ["my cert (1).p12", "my-cert-1-.p12"], ["憑證.pem", "pem"], ["_x", "x"]] as const) {
      expect(suggestName(from)).toBe(to);
    }
    expect(checkFile({ name: suggestName(`${"a".repeat(80)}.pem`), about: "", picked: true }, [], null)).toEqual({});
  });

  it("檔名、說明與大小的規則與 core 相同", () => {
    const ok = { name: "app.env", about: "", picked: true };
    expect(checkFile(ok, [], null)).toEqual({});
    expect(Object.keys(checkFile({ name: "", about: "", picked: false }, [], null))).toEqual(["file", "name"]);
    for (const name of [".env", "../a", "a/b", "a b", "ａ", "a".repeat(65)]) expect(checkFile({ ...ok, name }, [], null).name, name).toBeTruthy();
    expect(checkFile({ ...ok, name: "App.env" }, have, null).name).toBe("已有 App.env");
    expect(checkFile({ name: "", about: "", picked: false }, have, have[0]!)).toEqual({});
    expect(checkFile({ name: "", about: "", picked: false }, have, { ...have[0]!, ready: false }).file).toBeTruthy();
    expect(checkFile({ ...ok, about: "字".repeat(201) }, [], null).about).toBeTruthy();
    expect([0, 1, FILE_MAX, FILE_MAX + 1].map((n) => sizeError(n) === null)).toEqual([false, true, true, false]);
  });

  it("只送出和預設不同的勾選；太短的不能勾", () => {
    const keys = [key("A"), key("B", { default: false, masked: false }), key("C", { default: false, masked: false, short: true }), key("constructor", { default: false, masked: false })];
    expect(choices(keys, {})).toEqual({ mask: [], plain: [] });
    expect(choices(keys, { A: false, B: true, C: true, GONE: true })).toEqual({ mask: ["B"], plain: ["A"] });
    expect(keys.map((k) => isMasked(k, {}))).toEqual([true, false, false, false]);
    // 存著的選擇：沒改過就照樣送出，改回預設就不送
    const stored = [key("A", { masked: false }), key("B", { default: false, masked: true })];
    expect(choices(stored, {})).toEqual({ mask: ["B"], plain: ["A"] });
    expect(choices(stored, { A: true, B: false })).toEqual({ mask: [], plain: [] });
  });

  it("core 的錯誤有中文；Agent 換到有檔案的環境要確認", () => {
    for (const e of ["app.env already exists in web; replace it instead", "no secret file app.env in web", "the file must have 1 byte to 64 KiB", "the secret files of all environments have too many values to compare in pushes (at most 800); mask fewer keys, or use a smaller file", "the secret files of web have too many values to mask (at most 200, 16 KiB together); mask fewer keys, or use a smaller file"]) expect(errorText(e), e).toMatch(/[\u4e00-\u9fff]/);
    const env = (name: string) => ({ name, secrets: [], secret_files: have, mcp: [], ssh: [], domains_mode: "inherit", domains: [], packages_mode: "inherit", npm: [], nuget: [], pypi: [] });
    expect(moveWidens(env("a"), env("b"))).toEqual(["機密檔案 app.env"]);
    expect(moveWidens(env("a"), env("a"))).toEqual([]);
  });
});
