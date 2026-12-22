import { describe, expect, it } from "vitest";
import { codeText, MARKET_STATUS, marketSourceError, confirmWord, itemsAction, itemsLabel, SHOWN_FILES, shownFiles, KIND_OPTIONS, nameError, shaRange, shortSource, sourceError, updateDraft, zh } from "../src/lib/claudeAdd";

const SHA = "0123456789abcdef0123456789abcdef01234567";

describe("新增 Skill、Plugin 的來源", () => {
  it("接受 github: 與 gitlab: 的完整 SHA", () => {
    expect(sourceError(`github:anthropics/skills@${SHA}/skills/pdf`)).toBeNull();
    expect(sourceError(`gitlab:group/sub/project@${SHA}/plugins/kit`)).toBeNull();
    expect(sourceError(`gitlab:42@${SHA}`)).toBeNull();
    expect(sourceError(`  github:o/r@${SHA}  `)).toBeNull();
  });

  it("接受網址、分支、tag 與 marketplace 的 plugin", () => {
    expect(sourceError("https://github.com/o/r/tree/main/skills/pdf")).toBeNull();
    expect(sourceError("https://gitlab.example.com/g/p/-/tree/feature/x/plugins/kit")).toBeNull();
    expect(sourceError("github:o/r:main/skills/pdf")).toBeNull();
    expect(sourceError("github:o/r:")).toBeNull();
    expect(sourceError("gitlab:g/p:v1.2.0")).toBeNull();
    expect(sourceError("kit@market")).toBeNull();
  });

  it("拒絕本機路徑、其他協定、短 SHA、大寫、穿越與特殊字元", () => {
    const FORMS = "來源要是 https:// 網址、github:、gitlab: 或 <plugin>@<marketplace>";
    const AT = "@ 後要是完整的 40 字元小寫 SHA；分支或 tag 請用 :<分支>";
    expect(sourceError("")).toBe("請輸入來源");
    expect(sourceError("~/skills/review")).toBe(FORMS);
    expect(sourceError(`GitHub:o/r@${SHA}`)).toBe(FORMS);
    expect(sourceError("http://github.com/o/r")).toBe(FORMS);
    expect(sourceError("file:///etc/passwd")).toBe(FORMS);
    expect(sourceError(".kit@market")).toBe(FORMS);
    expect(sourceError("https://github.com/o r")).toBe("網址有不允許的字元");
    expect(sourceError('https://github.com/o"r')).toBe("網址有不允許的字元");
    expect(sourceError("https://github.com/o/r\\x")).toBe("網址有不允許的字元");
    expect(sourceError("https://")).toBe("網址有不允許的字元");
    expect(sourceError("github:o/r@main")).toBe(AT);
    expect(sourceError(`github:o/r@${SHA.slice(0, 7)}`)).toBe(AT);
    expect(sourceError(`github:o/r@${SHA.toUpperCase()}`)).toBe(AT);
    expect(sourceError(`github:o@${SHA}`)).toBe("repo 要寫成 <owner>/<repo>");
    expect(sourceError(`gitlab:project@${SHA}`)).toBe("專案要寫成數字 ID 或 group/project");
    expect(sourceError(`github:o/r@${SHA}/../x`)).toBe("路徑不能有 . 或 ..");
    expect(sourceError("github:o/r:../x")).toBe("路徑不能有 . 或 ..");
    expect(sourceError("github:o/r:main/./x")).toBe("路徑不能有 . 或 ..");
    expect(sourceError(`github:o/r@${SHA}/a b`)).toBe("只能有英數與 . _ - / @ :");
    expect(sourceError(`github:-o/r@${SHA}`)).toBe("只能有英數與 . _ - / @ :");
    expect(sourceError("github:o/r")).toBe("格式：github:<owner>/<repo>@<commit SHA> 或 :<分支>[/<路徑>]");
    expect(sourceError(`github:o/r:main@${SHA}`)).toBe("格式：github:<owner>/<repo>@<commit SHA> 或 :<分支>[/<路徑>]");
  });

  it("名稱與種類", () => {
    expect(nameError("")).toBeNull();
    expect(nameError("review-kit.v2")).toBeNull();
    for (const bad of [".x", "-x", "a/b", "a b", "a".repeat(65)]) expect(nameError(bad)).not.toBeNull();
    expect(KIND_OPTIONS.map((k) => k.value)).toEqual(["", "skill", "plugin", "rule", "command", "agent", "output-style", "hook"]);
  });

  it("會執行程式的內容要輸入來源的 repo", () => {
    const p = { runs_code: [], binaries: 0 };
    expect(confirmWord(p)).toBe(null);
    expect(confirmWord({ ...p, runs_code: ["hooks.json"], confirm: "acme/kit" })).toBe("acme/kit");
    expect(confirmWord({ ...p, runs_code: ["hooks.json"] })).toBe("yes");
    expect(confirmWord({ ...p, binaries: 1, confirm: "acme/kit" })).toBe("acme/kit");
  });

  it("多個項目：名稱加總數，新增與取代分開算", () => {
    const one = { item: "skills/a", replacing: false };
    const two = { item: "skills/b", replacing: true };
    expect(itemsLabel([one])).toBe("skills/a");
    expect(itemsLabel([one, two])).toBe("skills/a 等 2 個項目");
    expect(itemsAction([one])).toBe("新增");
    expect(itemsAction([two])).toBe("取代同名的項目");
    expect(itemsAction([one, two])).toBe("新增 1 個、取代同名的 1 個");
    expect(itemsAction([two, two])).toBe("取代同名的 2 個");
    expect(itemsAction([one, one])).toBe("新增 2 個");
  });
});

describe("zh", () => {
  it("把 core 的英文提醒與原因換成中文，不認得的保留原文", () => {
    expect(zh("plugin hooks (hooks/hooks.json)")).toBe("plugin 的 hook (hooks/hooks.json)");
    expect(zh("hooks or MCP servers in the frontmatter of skills/x/SKILL.md")).toBe("skills/x/SKILL.md 的 frontmatter 有 hook 或 MCP server");
    expect(zh("mcpServers in plugin.json")).toBe("plugin.json 的 mcpServers");
    expect(zh("background monitors (monitors/monitors.json)")).toBe("背景執行的 monitor (monitors/monitors.json)");
    expect(zh("commands added to PATH (bin/)")).toBe("加入 PATH 的指令 (bin/)");
    expect(zh("monitors in plugin.json")).toBe("plugin.json 的 monitors (背景執行的 monitor)");
    expect(zh("experimental.monitors in plugin.json")).toBe("plugin.json 的 experimental.monitors (背景執行的 monitor)");
    expect(zh("and 12 more")).toBe("另外 12 項");
    expect(zh("3 files that run code are not listed below; read them in the source")).toBe("3 個會執行程式的檔案沒有列在下方，請到來源查看");
    expect(zh("something new")).toBe("something new");
  });
});

describe("更新", () => {
  const sha = "0123456789abcdef0123456789abcdef01234567";
  it("updateDraft：來源、種類、名稱沿用；沒有來源或格式不對時為 null", () => {
    expect(updateDraft({ key: "plugins/kit", files: 1, bytes: 1, source: `github:o/r@${sha}/plugins/kit` })).toEqual({
      item: "plugins/kit",
      source: `github:o/r@${sha}/plugins/kit`,
      kind: "plugin",
      name: "kit",
    });
    expect(updateDraft({ key: "output-styles/s", files: 1, bytes: 1, source: `gitlab:7@${sha}` })?.kind).toBe("output-style");
    for (const bad of [
      { key: "skills/pdf", files: 1, bytes: 1 },
      { key: "skills/pdf", files: 1, bytes: 1, source: "/home/u/pdf" },
      { key: "skills/pdf", files: 1, bytes: 1, source: "github:o/r@main/x" },
      { key: "unknown/pdf", files: 1, bytes: 1, source: `github:o/r@${sha}` },
      { key: "skills/a/b", files: 1, bytes: 1, source: `github:o/r@${sha}` },
      { key: "skills", files: 1, bytes: 1, source: `github:o/r@${sha}` },
      // 以分支或 marketplace 加入的改用「更新」
      { key: "skills/pdf", files: 1, bytes: 1, source: `github:o/r@${sha}/x`, track: "github:o/r:main/x" },
      { key: "skills/pdf", files: 1, bytes: 1, source: "github:o/r:main/x" },
    ]) {
      expect(updateDraft(bad), JSON.stringify(bad)).toBeNull();
    }
  });
  it("shaRange 與 shortSource", () => {
    expect(shaRange(`github:o/r@${sha}/x`)).toEqual([11, 51]);
    expect(shaRange(`gitlab:g/p@${sha}`)).toEqual([11, 51]);
    expect(shaRange(`github:o/r@${sha}0/x`)).toBeNull();
    expect(shortSource(`github:o/r@${sha}/skills/x`)).toBe("github:o/r@01234567/skills/x");
    expect(shortSource("github:o/r@main")).toBe("github:o/r@main");
  });
});

describe("codeText", () => {
  it("只翻譯結尾的截斷標示", () => {
    expect(codeText("echo hi\n… (truncated; read the rest in the source)")).toBe("echo hi\n… (已截斷，其餘請到來源查看)");
    const mid = "x\n… (truncated; read the rest in the source)\ny";
    expect(codeText(mid)).toBe(mid);
    expect(codeText("plugin hooks (hooks/hooks.json)")).toBe("plugin hooks (hooks/hooks.json)");
  });
});

describe("shownFiles", () => {
  it("會執行程式的檔案一律列出，其他的補到上限", () => {
    const plain = Array.from({ length: 80 }, (_, i) => ({ path: `f${i}` }));
    const code = [{ path: "z/hooks.json", text: "{}" }, { path: "z/.mcp.json", text: "{}" }];
    const shown = shownFiles([...plain, ...code]);
    expect(shown).toHaveLength(SHOWN_FILES);
    expect(shown.slice(-2)).toEqual(code);
    expect(shownFiles(plain.slice(0, 3))).toHaveLength(3);
  });
});

describe("marketplace", () => {
  it("登錄的來源只能是 repo (不是 <plugin>@<marketplace>)", () => {
    expect(marketSourceError("https://github.com/acme/market")).toBeNull();
    expect(marketSourceError("github:acme/market:main")).toBeNull();
    expect(marketSourceError("")).toBe("請輸入來源");
    for (const bad of ["kit@acme", "~/market", "http://github.com/acme/market"]) expect(marketSourceError(bad)).toBe("要是 repo 的 https:// 網址、github: 或 gitlab:");
    expect(marketSourceError("github:acme@main")).not.toBeNull();
  });

  it("狀態都有顯示文字", () => {
    expect(Object.keys(MARKET_STATUS).sort()).toEqual(["installed", "not_installed", "unsupported", "update"]);
  });
});
