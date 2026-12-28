import { describe, expect, it } from "vitest";
import { errorText } from "../src/lib/coreText";
import { bypassesConnector, checkSecret, EMPTY_SECRET } from "../src/lib/envSecrets";
import { moveWidens } from "../src/lib/environments";

const ok = { name: "SENTRY_TOKEN", value: "12345678", about: "" };
const have = [{ name: "SENTRY_TOKEN", about: "", ready: true }];

describe("環境的 Secret", () => {
  it("名稱、值、說明的規則與 core 相同", () => {
    expect(checkSecret(ok, [], false)).toEqual({});
    expect(Object.keys(checkSecret(EMPTY_SECRET, [], false)).sort()).toEqual(["name", "value"]);
    for (const name of ["a", "1A", "_A", "A-B", "A B", "Ａ", "A".repeat(65)]) expect(checkSecret({ ...ok, name }, [], false).name, name).toBeTruthy();
    for (const value of ["1234567", "1234 5678", "12345678\n", "密碼密碼密碼密碼", "a".repeat(4096)]) expect(checkSecret({ ...ok, value }, [], false).value, value).toBeTruthy();
    expect(checkSecret({ ...ok, about: "字".repeat(201) }, [], false).about).toBeTruthy();
  });

  it("新增時不可同名；修改時值可以留空", () => {
    expect(checkSecret(ok, have, false)).toEqual({ name: "已有 SENTRY_TOKEN" });
    expect(checkSecret({ ...ok, value: "" }, have, true)).toEqual({});
    expect(checkSecret({ ...ok, value: "short" }, have, true).value).toBeTruthy();
  });

  it("提醒 GitLab、GitHub 的 token", () => {
    for (const f of [{ name: "GITLAB_TOKEN", value: "" }, { name: "GH_TOKEN", value: "" }, { name: "DEPLOY", value: "glpat-x" }, { name: "DEPLOY", value: "github_pat_x" }]) expect(bypassesConnector(f), f.name).toBe(true);
    for (const f of [ok, { name: "HIGH_SCORE", value: "x" }]) expect(bypassesConnector(f), f.name).toBe(false);
  });

  it("Agent 換到有 Secret 的環境要確認", () => {
    const env = (name: string, secrets = have) => ({ name, secrets, secret_files: [], mcp: [], ssh: [], domains_mode: "inherit", domains: [], packages_mode: "inherit", npm: [], nuget: [], pypi: [] });
    expect(moveWidens(env("a"), env("b"))).toEqual(["Agent 的 Secret SENTRY_TOKEN"]);
    expect(moveWidens(env("a"), env("a"))).toEqual([]);
    expect(moveWidens(env("a"), env("b", []))).toEqual([]);
  });

  it("core 的錯誤有中文", () => {
    expect(errorText("this name is used by the system, uran or the container engine; choose another one")).toContain("換一個");
    expect(errorText("A already exists in web; replace its value instead")).toContain("已有 A");
    expect(errorText("no secret A in web")).toContain("已經移除");
    expect(errorText("environments.web: at most 32 secrets")).toContain("32");
  });
});
