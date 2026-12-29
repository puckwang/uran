import { describe, expect, it } from "vitest";
import type { AuditRecord, Ecosystem, EnvironmentView } from "../src/api/types";
import { domainCovered, moveWidens, packageCovered, unaffectedEnvs, wideAdditions, type EnvLists } from "../src/lib/environments";
import { allowFor } from "../src/pages/Audit";
import { removedText } from "../src/pages/Settings";

type Lists = EnvLists & Pick<EnvironmentView, "name" | "ssh" | "secrets" | "secret_files" | "mcp">;
const lists = (over: Partial<Lists> = {}): Lists => ({ name: "a", ssh: [], secrets: [], secret_files: [], mcp: [], domains_mode: "inherit", domains: [], packages_mode: "inherit", npm: [], nuget: [], pypi: [], ...over });
const env = (name: string, over: Partial<EnvLists> = {}) => ({ ...lists(over), name }) as EnvironmentView;
const net = (domain: string, paused = false) => ({ domain, include_subdomains: domain.startsWith("."), paused });

describe("儲存環境前的放寬", () => {
  it("新增含子網域、含 * 的項目，或改成也用全域白名單", () => {
    const before = lists({ domains_mode: "append", domains: [".old.com"], packages_mode: "ignore", npm: ["react"] });
    expect(wideAdditions(before, { ...before, domains: [".old.com", "a.com"], npm: ["react", "vite"] })).toEqual([]);
    expect(wideAdditions(before, { ...before, domains: [".old.com", ".github.com"], npm: ["@scope/*"] })).toEqual([".github.com (含子網域)", "npm @scope/*"]);
    expect(wideAdditions(before, { ...before, domains: ["10.0.0.5"], npm: [] })).toEqual(["10.0.0.5 (任何 TCP 連線)"]);
    expect(wideAdditions(before, { ...before, packages_mode: "append" })).toEqual(["全域的套件白名單"]);
  });
  it("繼承全域時自己的清單沒有作用：改成附加才算新增", () => {
    const before = lists({ domains: [".github.com"] });
    expect(wideAdditions(before, before)).toEqual([]);
    expect(wideAdditions(before, { ...before, domains_mode: "append" })).toEqual([".github.com (含子網域)"]);
  });
});

describe("換環境多出來的範圍", () => {
  it("對方自己的項目與全域白名單", () => {
    expect(moveWidens(lists(), lists())).toEqual([]);
    expect(moveWidens(lists(), lists({ domains_mode: "ignore", packages_mode: "ignore" }))).toEqual([]);
    expect(moveWidens(lists({ domains_mode: "ignore", packages_mode: "ignore" }), lists())).toEqual(["全域的網域白名單", "全域的套件白名單"]);
    expect(moveWidens(lists(), lists({ domains_mode: "append", domains: ["a.com"], packages_mode: "ignore", npm: ["1", "2", "3", "4", "5", "6"] }))).toEqual(["網域 a.com", "npm 1、2、3、4、5 等 6 個"]);
    const key = (...destinations: string[]) => ({ name: "k", destinations, fingerprint: null, authorized_key: null, host_fingerprints: [] });
    expect(moveWidens(lists({ ssh: [key("a@x.example:22")] }), lists({ ssh: [key("a@x.example:22"), key("a@x.example:22", "root@x.example:22")] }))).toEqual(["SSH 登入 root@x.example:22"]);
    // 暫停的拿不到，不算多出來的
    expect(moveWidens(lists(), lists({ name: "b", ssh: [{ ...key("a@x.example:22"), paused: true }], secrets: [{ name: "T", about: "", ready: true, paused: true }], secret_files: [{ name: "f.env", about: "", bytes: 1, ready: true }] }))).toEqual(["機密檔案 f.env"]);
  });
  it("讀不到其中一個時也要確認", () => {
    expect(moveWidens(undefined, lists())).toHaveLength(1);
    expect(moveWidens(lists(), undefined)).toHaveLength(1);
  });
});

describe("一鍵允許", () => {
  const blocked = { ts: "", agent: "10.0.0.2", name: "api.github.com:443", group: "CONNECT", detail: "0", outcome: "blocked" } as AuditRecord;
  const denied = { ts: "", agent: "web", name: "left-pad", group: "npm", detail: "get 1.0.0", outcome: "deny:not-allowlisted" } as AuditRecord;
  it("只有暫停中的項目涵蓋：不是「已允許」，連到設定恢復", () => {
    expect(domainCovered("github.com", [net("github.com", true)])).toBe("paused");
    expect(domainCovered("api.github.com", [net(".github.com", true)])).toBe("paused");
    expect(domainCovered("github.com", [net("github.com", true), net(".github.com")])).toBe(true);
    expect(allowFor("hosts", blocked, { network: [net(".github.com", true)], packages: null })).toMatchObject({ label: "已暫停", href: "#/settings/network" });
    expect(allowFor("hosts", blocked, { network: [net(".github.com")], packages: null })).toBe("done");
  });
  it("套件：萬用字元與各 registry 的寫法也算涵蓋；只有暫停中的涵蓋時到設定恢復", () => {
    const list = (ecosystem: Ecosystem, name: string, paused = false) => [{ ecosystem, name, paused }];
    for (const [eco, entry, name, covered] of [
      ["npm", "@types/*", "@types/node", true],
      ["npm", "*", "left-pad", true],
      ["npm", "a*b*c", "a1b2c", true],
      ["npm", "a*b*c", "acb", false],
      ["npm", "ab*ba", "aba", false],
      ["npm", "React", "react", false],
      ["npm", "@types/*", "types/node", false],
      ["npm", "a.c", "abc", false],
      ["nuget", "Dapper", "dapper", true],
      ["nuget", "newtonsoft.*", "Newtonsoft.Json", true],
      ["pypi", "typing_extensions", "Typing.-Extensions", true],
      ["pypi", "requests", "requests-toolbelt", false],
    ] as const) {
      expect(packageCovered(eco, name, list(eco, entry)), `${entry} ${name}`).toBe(covered);
      expect(packageCovered(eco, name, list(eco, entry, true)), `${entry} ${name}`).toBe(covered && "paused");
    }
    expect(packageCovered("pypi", "dapper", list("nuget", "dapper"))).toBe(false);
    expect(packageCovered("npm", "a", [...list("npm", "*", true), ...list("npm", "a")])).toBe(true);
    const types = { ...denied, name: "@types/node" };
    expect(allowFor("packages", types, { network: null, packages: list("npm", "@types/*", true) })).toMatchObject({ label: "已暫停" });
    expect(allowFor("packages", types, { network: null, packages: list("npm", "@types/*") })).toBe("done");
  });
  it("環境只用自己的清單：連到環境，不加全域白名單", () => {
    const own = env("web", { domains_mode: "ignore", packages_mode: "ignore" });
    // 全域已允許也仍被擋
    expect(allowFor("hosts", blocked, { network: [net(".github.com")], packages: null, env: own })).toMatchObject({ href: "#/environments/web?section=domains" });
    expect(allowFor("packages", denied, { network: null, packages: [{ ecosystem: "npm", name: "left-pad" }], env: own })).toMatchObject({ href: "#/environments/web?section=packages" });
    // 環境自己的清單已允許
    expect(allowFor("packages", denied, { network: null, packages: [], env: env("web", { packages_mode: "ignore", npm: ["left-pad"] }) })).toBe("done");
    expect(allowFor("hosts", blocked, { network: [], packages: null, env: env("web", { domains_mode: "ignore", domains: [".github.com"] }) })).toBe("done");
    // 附加全域的照常可以允許
    expect(allowFor("packages", denied, { network: null, packages: [], env: env("web", { packages_mode: "append" }) })).toHaveProperty("send");
    expect(allowFor("packages", denied, { network: null, packages: [{ ecosystem: "npm", name: "left-pad", paused: true }] })).toMatchObject({ label: "已暫停", href: "#/settings/packages" });
  });
  it("學習模式：加入後仍會擋的環境", () => {
    const envs = [env("default"), env("web", { packages_mode: "ignore" }), env("ci", { packages_mode: "ignore", npm: ["left-pad"] })];
    expect(unaffectedEnvs({ ecosystem: "npm", name: "left-pad", clients: ["default", "web", "ci"] }, envs)).toEqual(["web"]);
    expect(unaffectedEnvs({ ecosystem: "npm", name: "left-pad", clients: ["default"] }, envs)).toEqual([]);
  });
  it("移除後仍被其他項目允許的列出來；那個項目也一起移除的不列", () => {
    expect(removedText(["a.com"], [])).toBe("已移除 1 個網域");
    expect(removedText(["api.github.com", "b.com"], [["api.github.com", ".github.com"]])).toBe("已移除 2 個網域；api.github.com 仍被 .github.com 允許");
    expect(removedText(["api.github.com", ".github.com"], [["api.github.com", ".github.com"]])).toBe("已移除 2 個網域");
    expect(removedText(["a.com"], [["a.com", "mcp.web.sentry"]])).toBe("已移除 1 個網域；環境 web 仍因 MCP Server sentry 連得到 a.com");
  });
});
