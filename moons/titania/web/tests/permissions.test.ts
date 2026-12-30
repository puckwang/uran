import { describe, expect, it } from "vitest";
import type { PermissionMode, PermissionView } from "../src/api/types";
import { actionLabel, byPermission, kindOptions, loosened, loosenFacts, modesFor, savedText } from "../src/lib/permissions";

const p = (name: string, kind: string, mode: PermissionMode, def: PermissionMode = mode): PermissionView => ({ name, kind, mode, default: def });
const git = p("Bash(git config *)", "high", "deny");
const py = p("Bash(python3 -)", "stdin", "deny", "notify");
const sh = p("Bash(sh)", "shell", "silent", "ask");
const pkg = p("package", "action", "ask");

describe("內建規則", () => {
  it("放寬：模式變寬才算；恢復預設依各自的預設", () => {
    expect(loosened([git, pkg, sh], "ask")).toEqual([git]);
    expect(loosened([git, pkg, sh], "notify")).toEqual([git, pkg]);
    expect(loosened([git, sh], "deny")).toEqual([]);
    expect(loosened([py, sh, pkg], null)).toEqual([py]);
  });

  it("確認內容列出每一項的變化與風險；收緊與沒有變化時不確認", () => {
    expect(loosenFacts([sh], "ask")).toBeNull();
    expect(loosenFacts([git], "deny")).toBeNull();
    const facts = loosenFacts([git, pkg], "notify")!;
    expect(facts[0]).toEqual(["放寬", "Bash(git config *)：拒絕 → 執行並通知；允許新套件：詢問 → 執行並通知"]);
    expect(String(facts[1]![1])).toContain("憑證");
    const many = Array.from({ length: 8 }, (_, i) => p(`Bash(x${i})`, "upload", "ask"));
    expect(String(loosenFacts(many, "silent")![0]![1])).toMatch(/還有 3 項$/);
  });

  it("轉送以外的動作沒有拒絕；選取含它們時整批都沒有", () => {
    expect(modesFor([git])).toEqual(["deny", "ask", "notify", "silent"]);
    expect(modesFor([git, pkg])).toEqual(["ask", "notify", "silent"]);
    // 申請轉送可以拒絕
    const fwd = p("forward", "action", "ask");
    expect(modesFor([fwd])).toEqual(["deny", "ask", "notify", "silent"]);
    expect(modesFor([fwd, pkg])).toEqual(["ask", "notify", "silent"]);
    expect(loosenFacts([p("forward", "action", "deny")], "ask")).not.toBeNull();
  });

  it("篩選：名稱、說明、分類、改過的；規則取名同動作時不當成動作", () => {
    const f = (q: string, kind = "all", state: "all" | "changed" | PermissionMode = "all") => [git, py, sh, pkg].filter((x) => byPermission(x, { q, kind, state })).map((x) => x.name);
    expect(f("新套件")).toEqual(["package"]);
    expect(f("STDIN")).toEqual([py.name, sh.name]);
    expect(f("", "high")).toEqual([git.name]);
    expect(f("", "all", "changed")).toEqual([py.name, sh.name]);
    expect(f("", "all", "deny")).toEqual([git.name, py.name]);
    expect(actionLabel(p("component", "action", "ask"))).toBe("安裝環境元件");
    expect(actionLabel(p("package", "other", "ask"))).toBeNull();
    expect(actionLabel(p("constructor", "action", "ask"))).toBeNull();
    expect(kindOptions([sh, git, pkg, p("x", "newer", "ask")]).map((o) => o.value)).toEqual(["all", "action", "high", "shell", "newer"]);
  });

  it("只改動作時不提重建", () => {
    expect(savedText([pkg])).toBe("已儲存 1 項");
    expect(savedText([pkg, git])).toContain("重建 agent 容器");
  });
});
