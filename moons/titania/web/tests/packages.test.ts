import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { createElement } from "react";
import { ApprovalLine, ApprovalLead } from "../src/components/ApprovalSummary";
import { parseApproval } from "../src/lib/approvalText";
import { packagePage } from "../src/lib/packages";

const url = (eco: string, name: string) => packagePage(eco, name)?.url ?? null;

describe("套件的官方頁面", () => {
  it("npm、NuGet、PyPI", () => {
    expect(packagePage("npm", "left-pad")).toEqual({ site: "npmjs.com", url: "https://www.npmjs.com/package/left-pad" });
    expect(url("npm", "@types/node")).toBe("https://www.npmjs.com/package/@types/node");
    expect(url("npm", "JSONStream")).toBe("https://www.npmjs.com/package/JSONStream");
    expect(packagePage("nuget", "Newtonsoft.Json")).toEqual({ site: "nuget.org", url: "https://www.nuget.org/packages/Newtonsoft.Json" });
    expect(packagePage("pypi", "zope.interface")).toEqual({ site: "pypi.org", url: "https://pypi.org/project/zope.interface/" });
  });

  it("沒有單一頁面的沒有連結", () => {
    for (const [eco, n] of [["npm", "@types/*"], ["npm", "*"], ["pypi", "zope.*"], ["nuget", "Contoso.*"], ["cargo", "serde"], ["constructor", "x"], ["__proto__", "x"]] as const) expect(url(eco, n)).toBeNull();
  });

  it("離不開套件頁：路徑穿越、編碼、查詢、外部網址都沒有連結", () => {
    const bad = ["", ".", "..", "../login", "@a/..", "@a/../b", "@../x", "a/b", "a/../b", "%2e%2e", "@a%2fb", "a?x=1", "a#x", "a\\b", "//evil.example", "https://evil.example", "javascript:alert(1)", "a b", "a\n", "\u202ea", "JSONStre\u0430m", "@a/b/c", "a".repeat(215)];
    for (const eco of ["npm", "nuget", "pypi"]) for (const n of bad) expect(url(eco, n), `${eco} ${n}`).toBeNull();
    for (const eco of ["nuget", "pypi"]) expect(url(eco, "@scope/x")).toBeNull();
    // 收下的名稱經瀏覽器解析後不變
    for (const n of ["a..b", "@a/b..", "~x", "-", "_x"]) expect(new URL(url("npm", n)!).href).toBe(`https://www.npmjs.com/package/${n}`);
  });
});

describe("核准的套件名稱", () => {
  const a = (name: string) => ({ action: "package", agent: "main", summary: `main asks to allow the npm package ${name} in the web environment; reason: 需要` });
  const link = '<a href="https://www.npmjs.com/package/@scope/pkg" target="_blank" rel="noopener noreferrer" title="在 npmjs.com 開啟 @scope/pkg">@scope/pkg</a>';

  it("標題與一行的說明：只有名稱是連結", () => {
    expect(renderToStaticMarkup(createElement(ApprovalLead, { p: parseApproval(a("@scope/pkg"))! }))).toBe(`允許 npm 套件 ${link}`);
    expect(renderToStaticMarkup(createElement(ApprovalLine, { a: a("@scope/pkg") }))).toBe(`<span>允許 npm 套件 ${link}：環境 web，需要</span>`);
  });

  it("萬用字元與其他核准只有文字", () => {
    expect(renderToStaticMarkup(createElement(ApprovalLine, { a: a("@scope/*") }))).not.toContain("<a");
    expect(renderToStaticMarkup(createElement(ApprovalLine, { a: { action: "ask", agent: "main", summary: "main asks: 裝 npm package left-pad？" } }))).not.toContain("<a");
  });
});
