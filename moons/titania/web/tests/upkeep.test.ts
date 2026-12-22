import { describe, expect, it } from "vitest";
import type { RepoEntry, UpstreamView } from "../src/api/types";
import { authOptions, checkCa, checkCredential, credentialHint, checkUpstreamForm, checkUpstreamName, checkUpstreamUrl, EMPTY_UPSTREAM, isPlainHttp, moveName, publicShadowsPrivate, removeWidens, sortRepos, upstreamBody, upstreamsOf } from "../src/lib/upkeep";

const view = (ecosystem: "npm" | "nuget", position: number, name: string): UpstreamView => ({ ecosystem, position, name, url: `https://${name}.corp/`, auth: "none", secret: null, credential_set: false, ca: false, allow_http: false, public_redirect: "deny", default: false });

const CA = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";

describe("私有 registry 的順序", () => {
  it("依生態系篩選並依 position 排序", () => {
    const list = [view("npm", 2, "public"), view("nuget", 1, "feed"), view("npm", 1, "nexus"), view("npm", 3, "b")];
    expect(upstreamsOf(list, "npm").map((u) => u.name)).toEqual(["nexus", "public", "b"]);
    expect(upstreamsOf(list, "nuget").map((u) => u.name)).toEqual(["feed"]);
  });

  it("上移、下移交換相鄰的名稱；超出範圍為 null，原陣列不變", () => {
    const names = ["a", "b", "public"];
    expect(moveName(names, 1, -1)).toEqual(["b", "a", "public"]);
    expect(moveName(names, 1, 1)).toEqual(["a", "public", "b"]);
    expect(moveName(names, 0, -1)).toBeNull();
    expect(moveName(names, 2, 1)).toBeNull();
    expect(moveName(names, 5, -1)).toBeNull();
    expect(names).toEqual(["a", "b", "public"]);
  });

  it("public 排在任何私有之前才放寬 (同 core)", () => {
    expect(publicShadowsPrivate(["a", "b", "public"])).toBe(false);
    expect(publicShadowsPrivate(["a", "public", "b"])).toBe(true);
    expect(publicShadowsPrivate(["public", "a"])).toBe(true);
    expect(publicShadowsPrivate(["public"])).toBe(false);
    expect(publicShadowsPrivate(["a", "b"])).toBe(false);
  });

  it("移除私有：公有仍在或清單變空時放寬；移除公有不放寬 (同 core 的 remove)", () => {
    expect(removeWidens(["a", "b", "public"], "a")).toBe(true);
    expect(removeWidens(["a", "b", "public"], "public")).toBe(false);
    expect(removeWidens(["a", "b"], "a")).toBe(false);
    expect(removeWidens(["b"], "b")).toBe(true);
    expect(removeWidens(["a", "public"], "a")).toBe(true);
    expect(removeWidens(["a", "public"], "missing")).toBe(false);
  });
});

describe("新增私有 registry 的檢查", () => {
  it("名稱：小寫英數字開頭、1 到 32 字元、不可為 public", () => {
    for (const ok of ["a", "0", "nexus-1", "a".repeat(32)]) expect(checkUpstreamName(ok)).toBeNull();
    for (const bad of ["", "-a", "Nexus", "a_b", "a.b", "a".repeat(33), "public", "nexus "]) expect(checkUpstreamName(bad)).not.toBeNull();
  });

  it("網址：https；http 要 allow_http；NuGet 要 index.json；不含帳密、query、空白；最多 256", () => {
    expect(checkUpstreamUrl("npm", "https://nexus.corp/repository/npm", false)).toBeNull();
    expect(checkUpstreamUrl("nuget", "https://nexus.corp/repository/nuget/index.json", false)).toBeNull();
    expect(checkUpstreamUrl("nuget", "https://nexus.corp/repository/nuget/", false)).toMatch(/index\.json/);
    expect(checkUpstreamUrl("npm", "http://nexus.corp/", false)).toMatch(/允許 http/);
    expect(checkUpstreamUrl("npm", "http://nexus.corp/", true)).toBeNull();
    expect(checkUpstreamUrl("npm", "HTTPS://nexus.corp/", false)).not.toBeNull();
    expect(checkUpstreamUrl("npm", "ftp://nexus.corp/", true)).not.toBeNull();
    expect(checkUpstreamUrl("npm", "https://u:p@nexus.corp/", false)).not.toBeNull();
    expect(checkUpstreamUrl("npm", "https://nexus.corp/?a=1", false)).not.toBeNull();
    expect(checkUpstreamUrl("npm", "https://nexus.corp/ a", false)).not.toBeNull();
    expect(checkUpstreamUrl("npm", "", false)).not.toBeNull();
    const long = `https://n.corp/${"a".repeat(241)}`;
    expect(long.length).toBe(256);
    expect(checkUpstreamUrl("npm", long, false)).toBeNull();
    expect(checkUpstreamUrl("npm", `${long}a`, false)).not.toBeNull();
  });

  it("憑證：none 時不檢查；1 到 4095 個可見 ASCII；basic 要 帳號:密碼", () => {
    expect(checkCredential("none", "")).toBeNull();
    expect(checkCredential("bearer", "tok")).toBeNull();
    expect(checkCredential("bearer", "")).not.toBeNull();
    expect(checkCredential("bearer", "a b")).not.toBeNull();
    expect(checkCredential("bearer", "tök")).not.toBeNull();
    expect(checkCredential("bearer", "a".repeat(4095))).toBeNull();
    expect(checkCredential("bearer", "a".repeat(4096))).not.toBeNull();
    expect(checkCredential("basic", "user:pass")).toBeNull();
    expect(checkCredential("basic", "user:")).toBeNull();
    expect(checkCredential("basic", "userpass")).toMatch(/帳號:密碼/);
    expect(checkCredential("basic", ":pass")).toMatch(/帳號:密碼/);
  });

  it("CA：空白可省略；要有 BEGIN/END CERTIFICATE、不含私鑰、ASCII、64 KiB 以內", () => {
    expect(checkCa("")).toBeNull();
    expect(checkCa(CA)).toBeNull();
    expect(checkCa(CA.replace(/\n/g, "\r\n"))).toBeNull();
    expect(checkCa("MIIB")).not.toBeNull();
    expect(checkCa(`${CA}-----BEGIN PRIVATE KEY-----\n`)).toMatch(/私鑰/);
    expect(checkCa(`${CA}é`)).not.toBeNull();
    const pad = 65536 - CA.length;
    expect(checkCa(CA + "a".repeat(pad))).toBeNull();
    expect(checkCa(CA + "a".repeat(pad + 1))).toMatch(/64 KiB/);
  });

  it("API key 只限 NuGet", () => {
    expect(authOptions("npm")).toEqual(["none", "basic", "bearer"]);
    expect(authOptions("nuget")).toEqual(["none", "basic", "bearer", "apikey"]);
    const f = { ...EMPTY_UPSTREAM, name: "nexus", url: "https://nexus.corp/", auth: "apikey" as const, credential: "k" };
    expect(checkUpstreamForm(f).auth).not.toBeNull();
    expect(checkUpstreamForm({ ...f, ecosystem: "nuget", url: "https://nexus.corp/index.json" })).toEqual({ name: null, url: null, auth: null, credential: null, ca: null });
  });

  it("body：none 不帶憑證、CA 空白、不允許 http 與 redirect 拒絕 (預設) 時省略", () => {
    expect(upstreamBody({ ...EMPTY_UPSTREAM, name: "n", url: "https://n.corp/", credential: "left-over" })).toEqual({ ecosystem: "npm", name: "n", url: "https://n.corp/", auth: "none" });
    expect(upstreamBody({ ecosystem: "nuget", name: "f", url: "http://f.corp/index.json", auth: "basic", credential: "u:p", ca: CA, allowHttp: true, redirectNext: true })).toEqual({ ecosystem: "nuget", name: "f", url: "http://f.corp/index.json", auth: "basic", credential: "u:p", ca: CA, allow_http: true, public_redirect: "next" });
  });

  it("明文 http：允許 http 且網址為 http://", () => {
    expect(isPlainHttp({ url: "http://a.corp/", allowHttp: true })).toBe(true);
    expect(isPlainHttp({ url: "https://a.corp/", allowHttp: true })).toBe(false);
    expect(isPlainHttp({ url: "http://a.corp/", allowHttp: false })).toBe(false);
  });
});

describe("Repo 清單", () => {
  it("依 Agent、路徑排序，不改動路徑", () => {
    const r = (agent: string, path: string): RepoEntry => ({ agent, path, project: "", created_ms: 0, state: "unknown", bytes: null });
    const odd = `gitlab/g/a/1/re${String.fromCodePoint(0x200b)}po`;
    const out = sortRepos([r("reviewer", "b"), r("main", "z"), r("main", odd)]);
    expect(out.map((x) => [x.agent, x.path])).toEqual([
      ["main", odd],
      ["main", "z"],
      ["reviewer", "b"],
    ]);
  });
});

describe("憑證欄位的說明", () => {
  it("Basic：npm 與 NuGet 都是 帳號:密碼", () => {
    for (const eco of ["npm", "nuget"] as const) {
      const h = credentialHint(eco, "basic");
      expect(h.placeholder).toBe("帳號:密碼");
      expect(h.help).toContain("帳號:密碼");
    }
  });

  it("npm 的 Bearer 說明怎麼以 npm login 取得 token；NuGet 的 Bearer 不提 npm", () => {
    const npm = credentialHint("npm", "bearer");
    expect(npm.help).toContain("npm Bearer Token Realm");
    expect(npm.help).toContain("npm login --registry=<網址> --auth-type=legacy");
    expect(npm.help).toContain("_authToken=");
    expect(npm.placeholder).toBe("NpmToken.…");
    expect(credentialHint("nuget", "bearer").help).not.toContain("npm");
  });

  it("API key 提醒 Nexus 不一定接受以它讀取；無認證時沒有說明", () => {
    expect(credentialHint("nuget", "apikey").help).toContain("改用 Basic");
    expect(credentialHint("npm", "none")).toEqual({ help: "", placeholder: "" });
  });
});
