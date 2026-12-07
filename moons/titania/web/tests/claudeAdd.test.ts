import { describe, expect, it } from "vitest";
import { codeText, confirmWord, SHOWN_FILES, shownFiles, KIND_OPTIONS, nameError, shaRange, shortSource, sourceError, updateDraft, zh } from "../src/lib/claudeAdd";

const SHA = "0123456789abcdef0123456789abcdef01234567";

describe("新增 Skill、Plugin 的來源", () => {
  it("接受 github: 與 gitlab: 的完整 SHA", () => {
    expect(sourceError(`github:anthropics/skills@${SHA}/skills/pdf`)).toBeNull();
    expect(sourceError(`gitlab:group/sub/project@${SHA}/plugins/kit`)).toBeNull();
    expect(sourceError(`gitlab:42@${SHA}`)).toBeNull();
    expect(sourceError(`  github:o/r@${SHA}  `)).toBeNull();
  });

  it("拒絕本機路徑、其他協定、分支、短 SHA、大寫、穿越與特殊字元", () => {
    expect(sourceError("")).toBe("請輸入來源");
    expect(sourceError("~/skills/review")).toBe("來源要以 github: 或 gitlab: 開頭");
    expect(sourceError(`GitHub:o/r@${SHA}`)).toBe("來源要以 github: 或 gitlab: 開頭");
    expect(sourceError(`https://github.com/o/r@${SHA}`)).toBe("來源要以 github: 或 gitlab: 開頭");
    expect(sourceError("github:o/r@main")).toBe("commit 要是完整的 40 字元小寫 SHA (分支與 tag 會移動)");
    expect(sourceError(`github:o/r@${SHA.slice(0, 7)}`)).toBe("commit 要是完整的 40 字元小寫 SHA (分支與 tag 會移動)");
    expect(sourceError(`github:o/r@${SHA.toUpperCase()}`)).toBe("commit 要是完整的 40 字元小寫 SHA (分支與 tag 會移動)");
    expect(sourceError(`github:o@${SHA}`)).toBe("repo 要寫成 <owner>/<repo>");
    expect(sourceError(`gitlab:project@${SHA}`)).toBe("專案要寫成數字 ID 或 group/project");
    expect(sourceError(`github:o/r@${SHA}/../x`)).toBe("路徑不能有 . 或 ..");
    expect(sourceError(`github:o/r@${SHA}/a b`)).toBe("只能有英數與 . _ - / @");
    expect(sourceError(`github:-o/r@${SHA}`)).toBe("只能有英數與 . _ - / @");
    expect(sourceError("github:o/r")).toBe("格式：github:<owner>/<repo>@<commit SHA>[/<路徑>]");
  });

  it("名稱與種類", () => {
    expect(nameError("")).toBeNull();
    expect(nameError("review-kit.v2")).toBeNull();
    for (const bad of [".x", "-x", "a/b", "a b", "a".repeat(65)]) expect(nameError(bad)).not.toBeNull();
    expect(KIND_OPTIONS.map((k) => k.value)).toEqual(["", "skill", "plugin", "rule", "command", "agent", "output-style", "hook"]);
  });

  it("會執行程式的內容要輸入來源的 repo", () => {
    const p = { token: "t", item: "plugins/kit", replacing: false, files: [], runs_code: [], expires_in: 600 };
    expect(confirmWord(p)).toBe(null);
    expect(confirmWord({ ...p, runs_code: ["hooks.json"], confirm: "acme/kit" })).toBe("acme/kit");
    expect(confirmWord({ ...p, runs_code: ["hooks.json"] })).toBe("yes");
  });
});

describe("zh", () => {
  it("把 core 的英文提醒與原因換成中文，不認得的保留原文", () => {
    expect(zh("plugin hooks (hooks/hooks.json)")).toBe("plugin 的 hook (hooks/hooks.json)");
    expect(zh("hooks or MCP servers in the frontmatter of skills/x/SKILL.md")).toBe("skills/x/SKILL.md 的 frontmatter 有 hook 或 MCP server");
    expect(zh("mcpServers in plugin.json")).toBe("plugin.json 的 mcpServers");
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
