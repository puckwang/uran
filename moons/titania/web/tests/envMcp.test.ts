import { describe, expect, it } from "vitest";
import { errorText } from "../src/lib/coreText";
import { moveWidens } from "../src/lib/environments";
import { checkMcp, mcpHost, mcpHosts, mcpLoginCommand } from "../src/lib/envMcp";

const URL = "https://mcp.example.com/mcp";
const have = [{ name: "sentry", url: URL, secret: null, agents: [] }];

describe("環境的 MCP Server", () => {
  it("開放的網域與 core 相同 (proto 的 mcp_servers.rs)", () => {
    for (const [url, host] of [
      [URL, "mcp.example.com"],
      ["https://mcp.example.com", "mcp.example.com"],
      ["https://mcp.example.com?x=1", "mcp.example.com"],
      ["https://mcp.example.com:443/x", "mcp.example.com"],
      ["https://mcp.example.com:8443/x", "mcp.example.com:8443"],
    ])
      expect(mcpHost(url!), url).toEqual({ host });
  });

  it("不收的網址", () => {
    for (const url of [
      "",
      "http://mcp.example.com/",
      "HTTPS://mcp.example.com/",
      "https://",
      "https://MCP.example.com/",
      "https://127.0.0.1/",
      "https://127.0.0.1:8443/",
      "https://10.0.0.5:8443/",
      "https://nas.lan:8443/",
      "https://nas:8443/",
      "https://localhost:8443/",
      "https://a.example.0x7f/",
      "https://[::1]:8443/",
      "https://a.example.com@evil.example.net/",
      "https://a.example.com\\@evil.example.net/",
      "https://a.example.com/${TOKEN}",
      "https://a.example.com/#x",
      "https://a.example.com/a b",
      "https://a.example.com:0/",
      "https://a.example.com:3128/",
      `https://a.example.com/${"a".repeat(1024)}`,
    ])
      expect(mcpHost(url), url).toHaveProperty("error");
    expect(mcpHost("https://10.0.0.5/")).toEqual({ error: "只能用公開的網域，不可用 IP 位址或內網名稱" });
  });

  it("名稱：保留的、重複的不收", () => {
    expect(checkMcp({ name: "sentry", url: URL, secret: "" }, [])).toEqual({});
    for (const name of ["", "A", "1a", "a_b", "uran", "ide", "workspace", "computer-use", "uran-x", "claude-x", "a".repeat(33)]) expect(checkMcp({ name, url: URL, secret: "" }, []).name, name).toBeTruthy();
    expect(checkMcp({ name: "sentry", url: URL, secret: "" }, have).name).toContain("已有 sentry");
  });

  it("換到有 MCP Server 的環境：多了網域要確認", () => {
    const env = (name: string, mcp = have, domains: string[] = []) => ({ name, mcp, secrets: [], secret_files: [], ssh: [], domains_mode: "append", domains, packages_mode: "inherit", npm: [], nuget: [], pypi: [] });
    expect(moveWidens(env("a", []), env("b"))).toEqual(["MCP Server 的網域 mcp.example.com"]);
    expect(moveWidens(env("a"), env("b"))).toEqual([]);
    expect(moveWidens(env("a", [], [".example.com"]), env("b"))).toEqual([]);
    expect(mcpHosts({ mcp: [...have, ...have] })).toEqual(["mcp.example.com"]);
    expect(mcpLoginCommand("web", "sentry")).toBe("uran env mcp login web sentry");
  });

  it("core 的錯誤有中文", () => {
    expect(errorText("sentry already exists in web; remove it first to change it")).toContain("先移除");
    expect(errorText("no MCP server sentry in web")).toBe("sentry 已經移除");
    expect(errorText("no secret A in web; add it first")).toContain("Agent 的 Secret");
    expect(errorText("the MCP server sentry of web signs in with A; remove the server first")).toContain("先移除 sentry");
    expect(errorText("environments.web: at most 16 MCP servers")).toContain("16");
  });
});
