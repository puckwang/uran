import { describe, expect, it } from "vitest";
import type { ConfigEntry } from "../src/api/types";
import { secretValue, buildChanges, changedRows, checkSecret, configClash, draftOf, draftText, FORMS, HELP, needsStart, pendingTip, permChanges, permState, riskOf, rowKeys, rowsOf, splitList, toggleSubset, toValue, type Draft, type Group, type Kind } from "../src/lib/settings";

const entries: ConfigEntry[] = [
  { key: "engine", value: "auto", writable: true, pending: false },
  { key: "workspace", value: "/home/u/ws", writable: true, pending: true },
  { key: "agent.memory", value: "8g", writable: true, pending: false },
  { key: "agent.telemetry", value: false, writable: true, pending: false },
  { key: "agent.git_user_name", value: "Claude", writable: true, pending: false },
  { key: "agent.image_max_age_days", value: 7, writable: true, pending: false },
  { key: "agent.apt_packages", value: ["jq"], writable: false, pending: false },
  { key: "gitlab.mr.trusted_users", value: null, writable: true, pending: false },
];
const writable = (k: string) => entries.find((e) => e.key === k)?.writable === true;

describe("設定表單", () => {
  it("每個分頁的鍵不重複，且與 proto 的 141 個鍵相同 (三態權限一列兩個鍵；資料庫的開關在「功能」與「資料庫」都有)", () => {
    const keys = Object.values(FORMS).flatMap((g: Group[]) => rowsOf(g).flatMap(rowKeys));
    expect(keys.filter((k, i) => keys.indexOf(k) !== i)).toEqual(["db.enabled"]);
    expect(new Set(keys).size).toBe(141);
  });

  it("三態權限：兩個鍵 ↔ 允許、詢問、拒絕", () => {
    const row = (op: string) => rowsOf([...FORMS.permissions, ...FORMS.queue]).find((r) => r.key === `gitlab.perm.${op}`)!;
    const kind = row("push").kind as Extract<Kind, { t: "perm" }>;
    const at = (allow: unknown, approval: unknown) => permState(kind, (k) => (k === "gitlab.allow.push" ? allow : approval) as never);
    expect(at(true, "auto")).toBe("allow");
    expect(at(true, "ask")).toBe("ask");
    expect(at(false, "auto")).toBe("deny");
    // 讀不到或不認得的值：開關當關閉、核准當詢問 (fail closed)
    expect(at(undefined, "auto")).toBe("deny");
    expect(at("true", "auto")).toBe("deny");
    expect(at(true, "AUTO")).toBe("ask");
    expect(at(true, null)).toBe("ask");
    expect(permChanges(kind, "allow")).toEqual([{ key: "gitlab.allow.push", value: true }, { key: "gitlab.approval.push", value: "auto" }]);
    expect(permChanges(kind, "ask")).toEqual([{ key: "gitlab.allow.push", value: true }, { key: "gitlab.approval.push", value: "ask" }]);
    expect(permChanges(kind, "deny")).toEqual([{ key: "gitlab.allow.push", value: false }]);
    for (const bad of ["", "Allow", "auto", "deny "]) expect(permChanges(kind, bad), bad).toBeNull();
    // 沒有開關的 (push_ci)：沒有拒絕
    const ci = row("push_ci").kind as Extract<Kind, { t: "perm" }>;
    expect(permChanges(ci, "deny")).toBeNull();
    expect(permChanges(ci, "allow")).toEqual([{ key: "gitlab.approval.push_ci", value: "auto" }]);
    // 送出：兩個鍵；不合格的回錯誤
    const base = { "gitlab.perm.push": "ask" };
    const rows = [row("push")];
    expect(buildChanges(rows, { ...base, "gitlab.perm.push": "deny" })).toEqual({ changes: [{ key: "gitlab.allow.push", value: false }] });
    expect(buildChanges(rows, { "gitlab.perm.push": "x" })).toEqual({ errors: { "gitlab.perm.push": "不在選項中" } });
    // 任一個鍵唯讀時整列不能改
    const w = (k: string) => k !== "gitlab.approval.push";
    expect(changedRows(FORMS.permissions, w, { ...base }, { ...base, "gitlab.perm.push": "allow" })).toEqual([]);
  });

  it("草稿：清單以逗號連接、未設定為空字串、開關為布林", () => {
    const d = draftOf(FORMS.agent, entries);
    expect(d["agent.memory"]).toBe("8g");
    expect(d["agent.telemetry"]).toBe(false);
    expect(d["agent.image_max_age_days"]).toBe("7");
    expect(d["agent.apt_packages"]).toBe("jq");
    expect(draftOf(FORMS["gitlab-mr"], entries)["gitlab.mr.trusted_users"]).toBe("");
  });

  it("沒有修改時不能儲存；改回原值也不算；唯讀的鍵不算", () => {
    const base = draftOf(FORMS.agent, entries);
    expect(changedRows(FORMS.agent, writable, base, { ...base })).toEqual([]);
    expect(changedRows(FORMS.agent, writable, base, { ...base, "agent.memory": "8g" })).toEqual([]);
    expect(changedRows(FORMS.agent, writable, base, { ...base, "agent.apt_packages": "jq curl" })).toEqual([]);
    const rows = changedRows(FORMS.agent, writable, base, { ...base, "agent.memory": "16g", "agent.telemetry": true });
    expect(rows.map((r) => r.key)).toEqual(["agent.memory", "agent.telemetry"]);
    const gl = draftOf(FORMS["gitlab-mr"], entries);
    // 清單只改分隔方式不算修改
    expect(changedRows(FORMS["gitlab-mr"], writable, { ...gl, "gitlab.mr.trusted_users": "a, b" }, { ...gl, "gitlab.mr.trusted_users": "a,b " })).toEqual([]);
  });

  it("送出的值：型別正確；清空文字為恢復預設 (null)；格式不對時回欄位錯誤", () => {
    const base = draftOf(FORMS.agent, entries);
    const draft = { ...base, "agent.memory": "", "agent.telemetry": true, "agent.image_max_age_days": "30" };
    const built = buildChanges(changedRows(FORMS.agent, writable, base, draft), draft);
    expect(built).toEqual({
      changes: [
        { key: "agent.memory", value: null },
        { key: "agent.image_max_age_days", value: 30 },
        { key: "agent.telemetry", value: true },
      ],
    });
    const bad = { ...base, "agent.image_max_age_days": "7.5", "agent.git_user_name": "a\u202eb" };
    expect(buildChanges(changedRows(FORMS.agent, writable, base, bad), bad)).toEqual({
      errors: { "agent.image_max_age_days": "需為 0 以上的整數", "agent.git_user_name": "不可包含 bidi 控制字元" },
    });
  });

  it("GitLab 的鍵分在 GitLab 的三個項目與任務佇列：每個鍵只出現一次，從 GitLab 建任務的在任務佇列", () => {
    const keys = (["gitlab", "gitlab-mr", "gitlab-push", "queue", "permissions"] as const).flatMap((s) => rowsOf(FORMS[s]).map((r) => r.key));
    expect(new Set(keys).size).toBe(keys.length);
    const queue = rowsOf(FORMS.queue).map((r) => r.key);
    for (const k of ["gitlab.allow.review_mr", "gitlab.allow.process_issue", "gitlab.mr.triggers", "gitlab.mr.label", "gitlab.issue.triggers", "gitlab.issue.label", "gitlab.trigger_users", "gitlab.mr.trigger_users", "gitlab.issue.trigger_users", "gitlab.mr.allow_untrusted_creators", "gitlab.issue.allow_untrusted_creators", "gitlab.poll_interval", "gitlab.perm.claim"]) expect(queue, k).toContain(k);
    const gitlab = rowsOf(FORMS.gitlab).map((r) => r.key);
    expect(gitlab).toContain("gitlab.trusted_users");
    expect(gitlab).not.toContain("gitlab.trigger_users");
    expect(rowsOf(FORMS.permissions).map((r) => r.key)).not.toContain("gitlab.perm.claim");
  });

  it("各型別的轉換", () => {
    const int = { t: "int" } as const;
    expect(toValue(int, "0")).toEqual({ value: 0 });
    expect(toValue(int, "1000000000")).toEqual({ value: 1_000_000_000 });
    for (const s of ["", "-1", "1e3", " 1", "1000000001", "０"]) expect("error" in toValue(int, s)).toBe(true);
    const ch = { t: "choice", options: [{ value: "auto", label: "auto" }] } as const;
    expect(toValue(ch, "auto")).toEqual({ value: "auto" });
    expect("error" in toValue(ch, "Auto")).toBe(true);
    expect(toValue({ t: "list" }, " a, b\tc ,")).toEqual({ value: ["a", "b", "c"] });
    // 一般清單清空為 []；沿用全域名單的清單清空為 null (恢復未設定)
    expect(toValue({ t: "list" }, " , ")).toEqual({ value: [] });
    expect(toValue({ t: "list", inherit: true }, " , ")).toEqual({ value: null });
    expect(toValue({ t: "list", inherit: true }, "a")).toEqual({ value: ["a"] });
    const mr = rowsOf(FORMS["gitlab-mr"]).find((r) => r.key === "gitlab.mr.trusted_users")!;
    expect(toValue(mr.kind, "")).toEqual({ value: null });
    // 觸發者：全域清空為 [] (沒有人)；MR 的清空為沿用全域
    const trig = rowsOf(FORMS.queue).find((r) => r.key === "gitlab.trigger_users")!;
    expect(toValue(trig.kind, "")).toEqual({ value: [] });
    const mrTrig = rowsOf(FORMS.queue).find((r) => r.key === "gitlab.mr.trigger_users")!;
    expect(toValue(mrTrig.kind, "")).toEqual({ value: null });
    expect(toValue({ t: "list" }, "")).toEqual({ value: [] });
    expect("error" in toValue({ t: "text" }, "x".repeat(256))).toBe(true);
    expect(toValue({ t: "text" }, "x".repeat(255))).toEqual({ value: "x".repeat(255) });
    expect(splitList("a,,b  c")).toEqual(["a", "b", "c"]);
  });

  it("LSP 語言：選項的子集合，依選項順序、不重複", () => {
    const lsp = rowsOf(FORMS.agent).find((r) => r.key === "agent.lsp")!.kind as Extract<Kind, { t: "subset" }>;
    expect(lsp.options.map((o) => o.value)).toEqual(["typescript", "python", "csharp"]);
    expect(lsp.options.find((o) => o.value === "csharp")!.warn).toBeTruthy();
    expect(toValue(lsp, "csharp\ntypescript\ncsharp")).toEqual({ value: ["typescript", "csharp"] });
    expect(toValue(lsp, "")).toEqual({ value: [] });
    for (const s of ["CSharp", "c#", "rust", "csharp\u0000", "ｃsharp"]) expect("error" in toValue(lsp, s)).toBe(true);
    expect(toggleSubset(lsp, "csharp", "typescript", true)).toBe("typescript\ncsharp");
    expect(toggleSubset(lsp, "typescript\ncsharp", "csharp", false)).toBe("typescript");
    // 順序不同不算修改
    const g: Group[] = [{ title: "", rows: [{ key: "agent.lsp", label: "", kind: lsp }] }];
    expect(changedRows(g, () => true, { "agent.lsp": "python\ntypescript" }, { "agent.lsp": "typescript\npython" })).toEqual([]);
    expect(changedRows(g, () => true, { "agent.lsp": "python" }, { "agent.lsp": "python\ncsharp" })).toHaveLength(1);
  });

  it("Secret 的值：1..=4095 個可見 ASCII", () => {
    expect(checkSecret("ghp_abc")).toBeNull();
    expect(checkSecret("a".repeat(4095))).toBeNull();
    for (const s of ["", "a".repeat(4096), "a b", "a\n", "é", "a\u202e", "a\u200b"]) expect(checkSecret(s)).not.toBeNull();
  });
});

describe("要在終端機確認的提案", () => {
  it("ⓘ 列出提議的值 (恢復預設時寫恢復預設)", () => {
    expect(pendingTip("/Volumes/Work")).toBe("提議的值：/Volumes/Work。確認後才套用 (輸入框是目前的值)");
    expect(pendingTip(null)).toBe("提議的值：恢復預設。確認後才套用 (輸入框是目前的值)");
    expect(pendingTip(undefined)).toBe(pendingTip(null));
    expect(pendingTip("")).toBe("提議的值：(空白)。確認後才套用 (輸入框是目前的值)");
  });
});

describe("降低防護的後果", () => {
  const rows = Object.values(FORMS).flatMap(rowsOf);
  const kindOf = (key: string) => rows.find((r) => r.key === key)!.kind;
  it("選到會降低防護的值才有；改回來就沒有", () => {
    expect(riskOf("gitlab.force_push", "allow")).toBe("遠端的 commit 可能遺失");
    for (const v of ["ask", "deny", ""]) expect(riskOf("gitlab.force_push", v)).toBeNull();
    expect(riskOf("agent.decoys", false)).toBe("憑證檔被讀取時不會發現");
    expect(riskOf("agent.decoys", true)).toBeNull();
    expect(riskOf("gitlab.comment_filters.mentions", "any")).toBe("可能一次通知很多人");
    expect(riskOf("gitlab.comment_filters.mentions", "trusted")).toBeNull();
    expect(riskOf("gitlab.bot_username", "x")).toBeNull();
  });
  it("手機遙控台：開啟，或勾了預設不勾的", () => {
    expect(riskOf("console.enabled", true)).toContain("claude.ai");
    expect(riskOf("console.enabled", false)).toBeNull();
    expect(riskOf("console.approve", "bash\nedit")).toBeNull();
    expect(riskOf("console.approve", "bash\npush_force")).not.toBeNull();
  });
  it("天數、清單與子集合", () => {
    for (const v of ["0", "1", "2", "01"]) expect(riskOf("agent.npm_min_age_days", v)).not.toBeNull();
    for (const v of ["", "3", "7", "20", "x"]) expect(riskOf("agent.npm_min_age_days", v)).toBeNull();
    expect(riskOf("gitlab.push_ci_merge_base", " \n")).toBeNull();
    expect(riskOf("gitlab.push_ci_merge_base", "group/app")).not.toBeNull();
    expect(riskOf("agent.decoy_locations", "system\nhome\nroot")).toBeNull();
    expect(riskOf("agent.decoy_locations", "system\nhome")).not.toBeNull();
    expect(riskOf("gitlab.repo_claude.keep", "claude_md\nclaude_rules")).toBeNull();
    expect(riskOf("gitlab.repo_claude.keep", "claude_md\nmcp")).not.toBeNull();
  });
  it("選項的值都存在：每個有後果的選項列，至少一個選項有、至少一個沒有", () => {
    const keys = rows.map((r) => r.key).filter((key) => {
      const k = kindOf(key);
      const values = k.t === "bool" ? [true, false] : k.t === "choice" ? k.options.map((o) => o.value) : k.t === "perm" ? ["allow", "ask", "deny"] : [];
      const risky = values.filter((v) => riskOf(key, v) !== null);
      if (risky.length === 0) return false;
      expect(risky.length, key).toBeLessThan(values.length);
      return true;
    });
    expect(keys).toHaveLength(37);
  });
});

describe("編輯期間在別處改過的設定", () => {
  const rows: Group[] = [{ title: "x", rows: [
    { key: "gitlab.bot_username", label: "名稱", kind: { t: "text" } },
    { key: "gitlab.trigger_users", label: "清單", kind: { t: "list" } },
    { key: "gitlab.perm.comment", label: "留言", kind: { t: "perm", allow: null, approval: "gitlab.approval.comment" } },
    { key: "gitlab.enabled", label: "開關", kind: { t: "bool" } },
  ] }];
  const clash = (base: Draft, draft: Draft, server: Draft) => configClash(changedRows(rows, () => true, base, draft), { base, draft }, server);
  const base: Draft = { "gitlab.bot_username": "a", "gitlab.trigger_users": "x\ny", "gitlab.perm.comment": "ask", "gitlab.enabled": false };
  it("兩邊都改成不同的值才列出，值用選項的名稱", () => {
    const draft = { ...base, "gitlab.bot_username": "mine", "gitlab.trigger_users": "x\nz", "gitlab.perm.comment": "allow" };
    expect(clash(base, draft, base)).toEqual([]);
    expect(clash(base, draft, { ...base, "gitlab.enabled": true })).toEqual([]);
    expect(clash(base, draft, { ...base, "gitlab.bot_username": "theirs", "gitlab.trigger_users": "", "gitlab.perm.comment": "deny" })).toEqual([
      { label: "名稱", theirs: "theirs", mine: "mine" },
      { label: "清單", theirs: "", mine: "x、z" },
      { label: "留言", theirs: "拒絕", mine: "允許" },
    ]);
    expect(draftText({ t: "bool" }, true)).toBe("開啟");
  });
  it("改成一樣的值 (清單的分隔方式不同也算) 不列", () => {
    expect(clash(base, { ...base, "gitlab.trigger_users": "x z", "gitlab.bot_username": "b" }, { ...base, "gitlab.trigger_users": "x\nz", "gitlab.bot_username": "b" })).toEqual([]);
  });
});

describe("GitHub 的設定", () => {
  it("每個鍵都有說明，三態權限用 github.* 的兩個鍵，改了要重啟", () => {
    const rows = rowsOf([...FORMS.github, ...FORMS.permissions]).filter((r) => r.key.startsWith("github."));
    expect(rows.flatMap(rowKeys).every((k) => k.startsWith("github."))).toBe(true);
    for (const r of rows) {
      expect(HELP[r.key], r.key).toBeTruthy();
      expect(needsStart(r.key)).toBe(true);
    }
    const pr = rows.find((r) => r.key === "github.perm.create_pr")!;
    expect(rowKeys(pr)).toEqual(["github.allow.create_pr", "github.approval.create_pr"]);
  });

  it("私鑰檔去掉頭尾兩行與換行；其他 Secret 與不成對的頭尾照原樣，仍會被擋下", () => {
    const pem = (kind: string, end = kind) => `-----BEGIN ${kind}-----\nMIIE\r\nabc+/=\n-----END ${end}-----\n`;
    for (const k of ["RSA PRIVATE KEY", "PRIVATE KEY"]) {
      expect(secretValue("github-app-key", pem(k))).toBe("MIIEabc+/=");
      // 單行輸入框貼上時瀏覽器會去掉換行
      expect(secretValue("github-app-key", pem(k).replace(/[\r\n]/g, ""))).toBe("MIIEabc+/=");
    }
    expect(secretValue("github-app-key", " MIIE abc ")).toBe("MIIEabc");
    expect(secretValue("github-app-key", pem("RSA PRIVATE KEY", "PRIVATE KEY"))).toContain("-----BEGIN");
    expect(secretValue("gitlab-bot-token", "a b")).toBe("a b");
    expect(checkSecret(secretValue("gitlab-bot-token", "a b"))).not.toBeNull();
  });
});

describe("Bash 規則的群組", () => {
  const rows = rowsOf(FORMS.permissions).filter((r) => r.key.startsWith("permissions."));
  it("在權限頁，選項是四種模式，有說明，重建 agent 容器後生效", () => {
    expect(rows.map((r) => r.key)).toEqual(["permissions.redefine", "permissions.package_source"]);
    for (const r of rows) {
      expect(r.kind.t === "choice" && r.kind.options.map((o) => o.value)).toEqual(["silent", "notify", "ask", "deny"]);
      expect(HELP[r.key]).toContain("重建 agent 容器後生效");
      expect(needsStart(r.key)).toBe(false);
    }
  });
  it("各條規則不同時 (mixed) 顯示說明，不是選項", () => {
    for (const r of rows) {
      expect(draftText(r.kind, "mixed")).toBe("各規則不同");
      expect(draftText(r.kind, "ask")).toBe("詢問");
    }
  });
});
