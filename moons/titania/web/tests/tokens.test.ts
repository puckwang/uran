import { describe, expect, it } from "vitest";
import { GITHUB_TOKEN_URL, gitlabTokenUrl } from "../src/lib/tokens";

describe("gitlabTokenUrl", () => {
  it("帶入名稱、說明與 api scope", () => {
    expect(gitlabTokenUrl("https://gitlab.example.com")).toBe(
      "https://gitlab.example.com/-/user_settings/personal_access_tokens?name=uran-bot&description=uran+GitLab+connector+%28oberon%29&scopes=api",
    );
  });

  it("保留 port 與子路徑，去掉結尾的斜線", () => {
    expect(gitlabTokenUrl(" https://git.example.com:8443/gitlab/ ")).toBe(
      "https://git.example.com:8443/gitlab/-/user_settings/personal_access_tokens?name=uran-bot&description=uran+GitLab+connector+%28oberon%29&scopes=api",
    );
  });

  it("主機名稱大小寫依 URL 正規化", () => {
    expect(gitlabTokenUrl("HTTPS://GitLab.Example.com")?.startsWith("https://gitlab.example.com/-/")).toBe(true);
  });

  it.each([
    null,
    undefined,
    "",
    "   ",
    "gitlab.example.com",
    "http://gitlab.example.com",
    "javascript:alert(1)",
    "data:text/html,x",
    "//gitlab.example.com",
    "https://user:pw@gitlab.example.com",
    "https://user@gitlab.example.com",
    "https://gitlab.example.com/?next=https://evil.example",
    "https://gitlab.example.com/#x",
    "https://",
  ])("不是單純的 https 網址時不產生連結：%s", (v) => {
    expect(gitlabTokenUrl(v)).toBeNull();
  });
});

describe("GITHUB_TOKEN_URL", () => {
  it("fine-grained 範本只要 Contents 讀寫", () => {
    const u = new URL(GITHUB_TOKEN_URL);
    expect(u.origin + u.pathname).toBe("https://github.com/settings/personal-access-tokens/new");
    expect(Object.fromEntries(u.searchParams)).toEqual({ name: "uran agent", description: "uran agent: git clone and push over HTTPS", contents: "write" });
    expect(u.searchParams.get("name")!.length).toBeLessThanOrEqual(40);
  });
});
