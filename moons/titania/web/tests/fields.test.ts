import { describe, expect, it } from "vitest";
import { approvalRisk, firstLines, noticeStale } from "../src/lib/approvals";
import { checkName, gitlabRef, looksLikeUrl, checkRange, checkSettingsJson, isMrTask, modeText, moveItem, mrRef, runSeconds } from "../src/lib/fields";
import { agentLabel, envContainerLabel } from "../src/lib/labels";
import { parseRoute } from "../src/lib/router";
import { approvalSorter, byExpiry, decidedText, scheduledApprovals, sortFor } from "../src/pages/Approvals";
import { ApiError } from "../src/api/client";
import { eachInOrder } from "../src/lib/batch";
import { amendDraft, batchError, checkAnswer, checkIid, checkProject, inScope, mrRequest } from "../src/pages/Tasks";
import { needsHuman } from "../src/lib/taskList";
import { buildEnvironment } from "../src/pages/Environments";
import { agentBody, agentFieldText, agentForm, filesNote, disabledFrom, joinList, mergeAgent, modesForm, handoffLoosening, mcpLoosening, pendingLoosening, quotaResumeLoosens, usable, type AgentForm } from "../src/lib/agentForm";
import { parsePermissionMode } from "../src/lib/agentModel";
import { BUILTIN_TOOLS } from "../src/lib/builtinTools";
import { modeState } from "../src/lib/modes";
import type { AgentDetail } from "../src/api/types";
import { defaultHttpsName, forwardable, forwardName, forwardPeriod, forwardUrl, stopBody, urlOf } from "../src/lib/forwards";

describe("Agent 與任務", () => {
  it("名稱與範圍", () => {
    for (const ok of ["a", "main", "auto-1", "a".repeat(32)]) expect(checkName(ok), ok).toBeNull();
    for (const bad of ["", "Main", "1a", "-a", "a_b", "a b", "a".repeat(33), "ａ", "main\n"]) expect(checkName(bad), bad).not.toBeNull();
    expect(checkRange("1", 1, 4)).toBeNull();
    expect(checkRange("4", 1, 4)).toBeNull();
    for (const bad of ["0", "5", "", "2.5", " 2", "-1", "２"]) expect(checkRange(bad, 1, 4), bad).not.toBeNull();
  });

  it("執行時間 (秒)", () => {
    const start = 1_000_000;
    expect(runSeconds(start, start + 61_999, 0)).toBe(61);
    expect(runSeconds(start, null, start + 5_000)).toBe(5);
    expect(runSeconds(start, start - 1, 0)).toBe(0);
  });

  it("分派順序的移動", () => {
    expect(moveItem(["a", "b", "c"], 0, 1)).toEqual(["b", "a", "c"]);
    expect(moveItem(["a", "b", "c"], 2, -1)).toEqual(["a", "c", "b"]);
    expect(moveItem(["a", "b", "c"], 0, -1)).toEqual(["a", "b", "c"]);
    expect(moveItem(["a", "b", "c"], 2, 1)).toEqual(["a", "b", "c"]);
    expect(moveItem(["a"], 5, 1)).toEqual(["a"]);
  });

  it("MR 的參照與 amend 任務的初始值", () => {
    expect(mrRef("x", "https://gitlab.example.com/group/sub/app/-/merge_requests/41")).toEqual({ project: "group/sub/app", iid: "41" });
    expect(mrRef("x", "https://gitlab.example.com/g/p/-/merge_requests/41#note_1")).toEqual({ project: "g/p", iid: "41" });
    expect(mrRef("MR !34 review: 修正", null)).toEqual({ project: "", iid: "34" });
    expect(mrRef("沒有 MR", "javascript:alert(1)")).toEqual({ project: "", iid: "" });
    expect(isMrTask("MR !3 review", null)).toBe(true);
    expect(isMrTask("整理", "https://g/x/-/merge_requests/3")).toBe(true);
    expect(isMrTask("整理 roadmap", null)).toBe(false);
    const t = { id: 1, title: "MR !41 review", body: "", status: "done", source: "gitlab", agent: "r", untrusted: false, created: "", updated: "", result: "需要修改" };
    expect(amendDraft(t, null)).toEqual({ kind: "mr", project: "", iid: "41", agent: "", body: "依 review 的結果修改這個 MR：\n\n需要修改" });
    // 送出：不指定 Agent 時省略 (依 Auto 的規則)
    expect(mrRequest({ kind: "issue", project: "g/p", iid: "4", agent: "", body: "" })).toEqual({ kind: "issue", project: "g/p", iid: 4, body: "" });
    expect(mrRequest({ project: "g/p", iid: "4", agent: "r", body: "x" })).toEqual({ kind: "mr", project: "g/p", iid: 4, agent: "r", body: "x" });
    expect(checkAnswer("用 postgres\n\t謝謝")).toBeNull();
    for (const bad of ["", "  \n", "a\u202eb", "x".repeat(4001)]) expect(checkAnswer(bad), bad).not.toBeNull();
    // request_human_takeover：只有 failed 且結果以前綴開頭
    expect(needsHuman({ status: "failed", result: "needs a human: 權限不足" })).toBe(true);
    expect(needsHuman({ status: "done", result: "needs a human: x" })).toBe(false);
    expect(needsHuman({ status: "failed", result: "error: needs a human: x" })).toBe(false);
    expect(needsHuman({ status: "failed", result: null })).toBe(false);
    expect(amendDraft({ ...t, result: null }, "https://g/a/b/-/merge_requests/9").body).toBe("");
    expect(checkProject("group/app")).toBeNull();
    expect(checkProject("42")).toBeNull();
    for (const bad of ["", "a b", "a\u202eb", "x".repeat(256)]) expect(checkProject(bad), bad).not.toBeNull();
    expect(checkIid("1")).toBeNull();
    for (const bad of ["0", "-1", "01", "1.5", "", "12345678901"]) expect(checkIid(bad), bad).not.toBeNull();
  });

  it("settings.json 需為 JSON 物件", () => {
    expect(checkSettingsJson("")).toBeNull();
    expect(checkSettingsJson('{"permissions":{}}')).toBeNull();
    expect(checkSettingsJson("[1]")).toBe("需為 JSON 物件");
    expect(checkSettingsJson("null")).toBe("需為 JSON 物件");
    expect(checkSettingsJson("{")).toBe("不是有效的 JSON");
  });

  it("狀態文字", () => {
    expect(agentLabel("off")).toEqual({ text: "關閉", tone: "off" });
    expect(agentLabel("idle")).toEqual({ text: "閒置", tone: "ok" });
    expect(envContainerLabel("stopped").text).toBe("已停止");
    expect(envContainerLabel("x\u202e").text).toBe("x�");
    expect(modeText("append")).toBe("全域加上自己的");
    expect(modeText("inherit")).toBe("繼承全域");
    expect(modeText("ignore")).toBe("只用自己的");
  });

  it("路由：舊的 Auto 頁導到任務、新的設定分頁", () => {
    expect(parseRoute("#/auto")).toEqual({ page: "tasks", id: null, filter: { status: "open", agent: "", q: "" } });
    expect(parseRoute("#/auto/x")).toEqual({ page: "overview" });
    expect(parseRoute("#/audit/auto")).toEqual({ page: "audit", tab: "runs", q: "" });
    for (const s of ["claude", "mirror", "cleanup"] as const) expect(parseRoute(`#/settings/${s}`)).toEqual({ page: "settings", section: s });
    expect(parseRoute("#/settings/environment")).toEqual({ page: "environments" });
  });
});

describe("Environment", () => {
  const base = { name: "web", domains_mode: "append", domains: "a.example.com\n.b.example.com", packages_mode: "ignore", npm: "react, vite", nuget: "", pypi: "", package_requests: "deny", lifecycle: "idle", idle_minutes: "30", memory: "# x\n\tcode" };
  it("草稿 → 送出的值", () => {
    expect(buildEnvironment(base)).toEqual({
      env: { name: "web", domains_mode: "append", domains: ["a.example.com", ".b.example.com"], packages_mode: "ignore", npm: ["react", "vite"], nuget: [], pypi: [], package_requests: "deny", lifecycle: "idle", idle_minutes: 30, memory: "# x\n\tcode" },
    });
  });
  it("不合格的欄位", () => {
    const errs = (d: Partial<typeof base>) => {
      const r = buildEnvironment({ ...base, ...d });
      return "errors" in r ? Object.keys(r.errors) : [];
    };
    expect(errs({ name: "Web" })).toEqual(["name"]);
    expect(errs({ idle_minutes: "4" })).toEqual(["idle_minutes"]);
    expect(errs({ idle_minutes: "1441" })).toEqual(["idle_minutes"]);
    expect(errs({ domains: "a\u200b.example.com" })).toEqual(["domains"]);
    expect(errs({ npm: "x".repeat(215) })).toEqual(["npm"]);
    expect(errs({ pypi: Array.from({ length: 501 }, (_, i) => `p${i}`).join(" ") })).toEqual(["pypi"]);
    expect(errs({ memory: "a\u202eb" })).toEqual(["memory"]);
  });
  it("停用的欄位不檢查：不是閒置停止時的分鐘數、繼承全域的清單", () => {
    const env = (d: Partial<typeof base>) => {
      const r = buildEnvironment({ ...base, ...d });
      return "env" in r ? r.env : r.errors;
    };
    // 先清空分鐘數再改為一直執行：可以儲存 (分鐘數用預設值)；合格的照送
    expect(env({ lifecycle: "always", idle_minutes: "" })).toMatchObject({ lifecycle: "always", idle_minutes: 30 });
    expect(env({ lifecycle: "always", idle_minutes: "45" })).toMatchObject({ idle_minutes: 45 });
    expect(env({ lifecycle: "idle", idle_minutes: "" })).toEqual({ idle_minutes: "5 到 1440 分鐘" });
    // 繼承全域：不合格的清單不擋儲存、也不送出；合格的保留
    expect(env({ domains_mode: "inherit", domains: "a\u200b.example.com" })).toMatchObject({ domains_mode: "inherit", domains: [] });
    expect(env({ domains_mode: "inherit" })).toMatchObject({ domains: ["a.example.com", ".b.example.com"] });
    expect(env({ packages_mode: "inherit", npm: "x".repeat(215), pypi: "requests" })).toMatchObject({ npm: [], pypi: ["requests"] });
    expect(Object.keys(env({ packages_mode: "append", npm: "x".repeat(215) }))).toEqual(["npm"]);
  });
});

describe("詳細頁的儲存按鈕：沒有修改時停用", () => {
  const detail = {
    name: "main",
    environment: "web",
    model: "opus",
    permission_mode: "plan",
    coordinates: ["x", "y"],
  } as unknown as AgentDetail;
  const modes = modeState(detail);
  const same = { environment: "web", model: "opus", permission_mode: "plan", modes: { ...modes, picked: ["y", "x"] }, icon: "", compact: "", compact_tokens: "", context_1m: "", subagent_model: "", read_gate: "", pending_approvals: "", pending_per_action: "", notify: "", confirm_later: true, retro: true, tune_self: true, propose_setting: true, draft_issue: true, request_learn_mode: true, uran_skill: true, browse: true, learn_flows: true, color: "", icon_only: false, quota_resume: "", files: "", remote: false, effort: "", handoff_to: "", mcp: "", disabled_tools: [] as string[] };
  /** 表單的值 (同 Agent 頁的欄位) 與伺服器的不同 */
  const agentDirty = (d: AgentDetail, { modes, disabled_tools, ...x }: typeof same) => {
    const form: AgentForm = { ...x, model: x.model.trim(), permission_mode: parsePermissionMode(x.permission_mode) ?? "", disabled_tools: joinList(disabled_tools), ...modesForm(modes) };
    const server = agentForm(d);
    return (Object.keys(server) as (keyof AgentForm)[]).some((k) => server[k] !== form[k]);
  };
  it("Agent 設定：儲存前重讀，沒改過的欄位用別處的新值，兩邊都改過的列為衝突", () => {
    const base = agentForm(detail);
    const fresh = { ...detail, model: "sonnet", permission_mode: "auto", coordinates: ["*"], effort: "high" };
    const mine = mergeAgent({ base, draft: { ...base, icon: "rocket" } }, fresh);
    expect(mine.clash).toEqual([]);
    const body = agentBody(fresh, mine.form);
    expect(body).toMatchObject({ name: "main", model: "sonnet", permission_mode: "auto", coordinates: ["*"], icon: "rocket" });
    // 沒改過的不送 (舊版 core 不認得)
    for (const k of ["effort", "modes", "thread_depth", "approves", "pending_approvals", "pending_per_action", "notify", "confirm_later", "retro", "tune_self", "propose_setting", "draft_issue", "request_learn_mode", "uran_skill", "browse", "learn_flows", "quota_resume", "files", "remote"]) expect(k in body, k).toBe(false);
    const both = mergeAgent({ base, draft: { ...base, model: "haiku" } }, fresh);
    expect(both.clash).toEqual(["model"]);
    expect(agentBody(fresh, both.form)).toMatchObject({ model: "haiku", permission_mode: "auto" });
    // 改成預設：送 null
    expect(agentBody(fresh, { ...agentForm(fresh), model: "", effort: "" })).toMatchObject({ model: null, effort: null });
  });
  it("瀏覽器通知：改過才送；關閉送 false，恢復預設送 null", () => {
    expect(agentBody(detail, { ...agentForm(detail), notify: "false" })).toMatchObject({ notify: false });
    const off = { ...detail, notify: false };
    expect(agentForm(off).notify).toBe("false");
    expect("notify" in agentBody(off, agentForm(off))).toBe(false);
    expect(agentBody(off, { ...agentForm(off), notify: "" })).toMatchObject({ notify: null });
    // 明確設為 true 同預設
    expect(agentForm({ ...detail, notify: true }).notify).toBe("");
  });
  it("遠端控制：改過才送；舊版 core 沒有這個欄位時視為關", () => {
    expect(agentForm(detail).remote).toBe(false);
    expect(agentBody(detail, { ...agentForm(detail), remote: true })).toMatchObject({ remote: true });
    const on = { ...detail, remote: true };
    expect("remote" in agentBody(on, agentForm(on))).toBe(false);
    expect(agentBody(on, { ...agentForm(on), remote: false })).toMatchObject({ remote: false });
  });
  it("檔案放在：改過才送；不能選的主機沒有值；還沒搬與沒搬成時說明", () => {
    expect(agentForm(detail).files).toBe("");
    expect("files" in agentBody(detail, agentForm(detail))).toBe(false);
    const mac = { ...detail, files: { want: "mac", now: "mac" } as const };
    expect("files" in agentBody(mac, agentForm(mac))).toBe(false);
    expect(agentBody(mac, { ...agentForm(mac), files: "vm" })).toMatchObject({ files: "vm" });
    expect(agentFieldText("files", { ...agentForm(mac), files: "vm" })).toBe("虛擬機");
    expect(filesNote(undefined)).toBeNull();
    expect(filesNote(mac.files)).toBeNull();
    expect(filesNote({ want: "vm", now: "mac" })).toEqual({ text: "檔案還在 Mac，下次重新啟動 uran 時搬移", warn: false });
    expect(filesNote({ want: "mac", now: "vm", problem: "A and a" })).toEqual({ text: "檔案還在虛擬機，上次沒搬成：A and a", warn: true });
  });
  it("配額用完後：改過才送，清空送 null", () => {
    const base = agentForm(detail);
    expect(agentBody(detail, { ...base, quota_resume: "notify" })).toMatchObject({ quota_resume: "notify" });
    const set = { ...detail, quota_resume: "off" };
    expect(agentBody(set, { ...agentForm(set), quota_resume: "" })).toMatchObject({ quota_resume: null });
    expect(agentFieldText("quota_resume", { ...base, quota_resume: "notify" })).toBe("只通知");
  });
  it("配額續跑：改成 auto (含清空成預設) 才算放寬；大小寫不同的值不算 auto", () => {
    const base = agentForm(detail);
    const loosens = (from: string, to: string) => quotaResumeLoosens({ ...base, quota_resume: from }, { ...base, quota_resume: to });
    expect(loosens("off", "auto")).toBe(true);
    expect(loosens("notify", "")).toBe(true);
    expect(loosens("off", "AUTO")).toBe(false);
    expect(loosens("off", "notify")).toBe(false);
    expect(loosens("", "off")).toBe(false);
    expect(loosens("auto", "")).toBe(false);
  });
  it("等待中的核准上限：改過才送，清空送 null；提高 (含和預設比) 才算放寬", () => {
    const base = agentForm(detail);
    expect(agentBody(detail, { ...base, pending_approvals: "50" })).toMatchObject({ pending_approvals: 50 });
    const set = { ...detail, pending_approvals: 50, pending_per_action: 1 };
    expect(agentBody(set, { ...agentForm(set), pending_approvals: "" })).toMatchObject({ pending_approvals: null });
    const up = (from: Partial<AgentForm>, to: Partial<AgentForm>) => pendingLoosening({ ...base, ...from }, { ...base, ...to });
    expect(up({}, { pending_approvals: "50", pending_per_action: "10" })).toEqual(["等待核准上限 20 → 50 筆", "同一種操作上限 3 → 10 筆"]);
    expect(up({ pending_per_action: "1" }, {})).toEqual(["同一種操作上限 1 → 3 筆"]);
    expect(up({ pending_approvals: "50" }, {})).toEqual([]);
    expect(up({}, { pending_approvals: "20", pending_per_action: "1" })).toEqual([]);
  });
  it("交接檔案：改過才送；多了對象 (含改成全部) 才算放寬", () => {
    const set = { ...detail, handoff_to: ["b", "a"] };
    const base = agentForm(set);
    expect(base.handoff_to).toBe("a,b");
    expect("handoff_to" in agentBody(set, base)).toBe(false);
    expect("handoff_to" in agentBody(detail, agentForm(detail)), "舊版 core 不認得").toBe(false);
    expect(agentBody(set, { ...base, handoff_to: "" })).toMatchObject({ handoff_to: [] });
    expect(agentBody(set, { ...base, handoff_to: "*" })).toMatchObject({ handoff_to: ["*"] });
    const more = (from: string, to: string) => handoffLoosening({ ...base, handoff_to: from }, { ...base, handoff_to: to });
    expect(more("a", "a,b")).toEqual(["b"]);
    expect(more("a,b", "a")).toEqual([]);
    expect(more("a", "*")).toEqual(["全部 Agent"]);
    expect(more("*", "a")).toEqual([]);
  });
  it("MCP Server：改過才送；換環境後有勾的一定送；多了才算放寬", () => {
    const set = { ...detail, mcp: ["sentry", "notion"] };
    const base = agentForm(set);
    expect(base.mcp).toBe("notion,sentry");
    expect("mcp" in agentBody(set, base)).toBe(false);
    expect("mcp" in agentBody(detail, agentForm(detail)), "舊版 core 不認得").toBe(false);
    expect(agentBody(set, { ...base, mcp: "" })).toMatchObject({ mcp: [] });
    const moved = { ...base, environment: "other" };
    expect(agentBody(set, moved), "同名的是另一個 Server").toMatchObject({ mcp: ["notion", "sentry"] });
    expect("mcp" in agentBody(detail, { ...agentForm(detail), environment: "other" })).toBe(false);
    expect(mcpLoosening(base, { ...base, mcp: "notion,sentry,x" })).toEqual(["x"]);
    expect(mcpLoosening(base, { ...base, mcp: "notion" })).toEqual([]);
    expect(mcpLoosening(base, moved)).toEqual(["notion", "sentry"]);
  });
  it("記下待追認：舊版 core 沒有回傳時視為開；改過才送", () => {
    const off = { ...detail, confirm_later: false };
    expect([agentForm(detail).confirm_later, agentForm(off).confirm_later]).toEqual([true, false]);
    expect(agentBody(detail, { ...agentForm(detail), confirm_later: false })).toMatchObject({ confirm_later: false });
    expect(agentBody(off, { ...agentForm(off), confirm_later: true })).toMatchObject({ confirm_later: true });
    expect("confirm_later" in agentBody(off, agentForm(off))).toBe(false);
  });
  it("自我檢討：預設開，改過才送", () => {
    const off = { ...detail, retro: false };
    expect([agentForm(detail).retro, agentForm(off).retro]).toEqual([true, false]);
    expect(agentBody(detail, { ...agentForm(detail), retro: false })).toMatchObject({ retro: false });
    expect(agentBody(off, { ...agentForm(off), retro: true })).toMatchObject({ retro: true });
    expect("retro" in agentBody(off, agentForm(off))).toBe(false);
  });
  it("自己調設定、提議改設定、起草 Issue、uran 使用說明：預設開，改過才送，互不影響", () => {
    for (const k of ["tune_self", "propose_setting", "draft_issue", "request_learn_mode", "uran_skill", "browse", "learn_flows"] as const) {
      const off = { ...detail, [k]: false };
      expect([agentForm(detail)[k], agentForm(off)[k]], k).toEqual([true, false]);
      expect(agentBody(detail, { ...agentForm(detail), [k]: false }), k).toEqual({ ...agentBody(detail, agentForm(detail)), [k]: false });
      expect(agentBody(off, { ...agentForm(off), [k]: true }), k).toMatchObject({ [k]: true });
      expect(k in agentBody(off, agentForm(off)), k).toBe(false);
    }
  });
  it("Agent 設定：與伺服器的值相同時沒有修改", () => {
    expect(agentDirty(detail, same)).toBe(false);
  });
  it("Agent 設定：任一欄位不同就是修改", () => {
    expect(agentDirty(detail, { ...same, environment: "default" })).toBe(true);
    expect(agentDirty(detail, { ...same, icon: "rocket" })).toBe(true);
    expect(agentDirty(detail, { ...same, modes: { ...same.modes, parallel: 2 } })).toBe(true);
    expect(agentDirty(detail, { ...same, compact: "0" })).toBe(true);
    expect(agentDirty({ ...detail, compact: 0 }, { ...same, compact: "0" })).toBe(false);
    expect(agentDirty({ ...detail, compact: 0 }, { ...same, compact: "" })).toBe(true);
    expect(agentDirty({ ...detail, parallel: 2 }, { ...same, modes: { ...same.modes, parallel: 2 } })).toBe(false);
    expect(agentDirty(detail, { ...same, effort: "high" })).toBe(true);
    expect(agentDirty({ ...detail, effort: "high" }, { ...same, effort: "high" })).toBe(false);
    expect(agentDirty({ ...detail, icon: "rocket" }, { ...same, icon: "rocket" })).toBe(false);
    // 省用量的設定：選單的字串與伺服器的值相同時不算修改
    expect(agentDirty(detail, { ...same, compact_tokens: "150000" })).toBe(true);
    expect(agentDirty({ ...detail, compact_tokens: 150000 }, { ...same, compact_tokens: "150000" })).toBe(false);
    expect(agentDirty(detail, { ...same, context_1m: "false" })).toBe(true);
    expect(agentDirty({ ...detail, context_1m: false }, { ...same, context_1m: "false" })).toBe(false);
    expect(agentDirty(detail, { ...same, subagent_model: "sonnet" })).toBe(true);
    expect(agentDirty({ ...detail, subagent_model: "sonnet" }, { ...same, subagent_model: "sonnet" })).toBe(false);
    expect(agentDirty(detail, { ...same, read_gate: "0" })).toBe(true);
    expect(agentDirty({ ...detail, read_gate: 0 }, { ...same, read_gate: "0" })).toBe(false);
    // 模型：前後空白不算修改，清空 (預設) 算
    expect(agentDirty(detail, { ...same, model: " opus " })).toBe(false);
    expect(agentDirty(detail, { ...same, model: "" })).toBe(true);
    expect(agentDirty(detail, { ...same, permission_mode: "" })).toBe(true);
    expect(agentDirty(detail, { ...same, permission_mode: "auto" })).toBe(true);
    // 清單外的值 (例：bypassPermissions) 當成沿用 settings.json
    expect(agentDirty({ ...detail, permission_mode: null }, { ...same, permission_mode: "bypassPermissions" })).toBe(false);
    expect(agentDirty(detail, { ...same, model: "sonnet" })).toBe(true);
    // 指揮：順序不同不算修改
    expect(agentDirty(detail, { ...same, modes: { ...same.modes, picked: ["x"] } })).toBe(true);
    expect(agentDirty(detail, { ...same, modes: { ...same.modes, tasks: true } })).toBe(true);
    expect(agentDirty(detail, { ...same, modes: { ...same.modes, depth: 2 } })).toBe(true);
    // 關掉的內建 tool：沒有欄位時為空，順序不同不算修改
    expect(agentDirty(detail, { ...same, disabled_tools: ["WebFetch"] })).toBe(true);
    expect(agentDirty({ ...detail, disabled_tools: ["WebFetch", "Agent"] }, { ...same, disabled_tools: ["Agent", "WebFetch"] })).toBe(false);
  });
  it("可用的內建 tool：存的是關掉的，來回轉換不變", () => {
    expect(usable("")).toEqual(BUILTIN_TOOLS);
    expect(disabledFrom(BUILTIN_TOOLS)).toBe("");
    const off = disabledFrom(BUILTIN_TOOLS.filter((t) => t !== "WebFetch"));
    expect(off).toBe("WebFetch");
    expect(usable(off)).not.toContain("WebFetch");
    expect(usable(off)).toHaveLength(BUILTIN_TOOLS.length - 1);
    expect(usable(disabledFrom([]))).toEqual([]);
    const form = { ...agentForm(detail), disabled_tools: off };
    expect(agentFieldText("disabled_tools", form)).toBe("除了 WebFetch 都可用");
    expect(agentFieldText("disabled_tools", { ...form, disabled_tools: "" })).toBe("全部");
    expect(agentBody(detail, form).disabled_tools).toEqual(["WebFetch"]);
  });
});

describe("核准的風險", () => {
  it("依動作分級", () => {
    const risk = (a: string, s = "") => approvalRisk(a, s).risk;
    for (const a of ["push ci", "approve", "approve MR", "auto untrusted", "force push", "改 CI 的 push", "forward", "Forward"]) expect(risk(a), a).toBe("high");
    for (const a of ["package", "related mrs", "claim", "transfer", "read mr", "review large MR"]) expect(risk(a), a).toBe("medium");
    for (const a of ["push", "continue agent chain", "", "<img>"]) expect(risk(a), a).toBe("low");
    expect(risk("push", "FORCE PUSH: replaces abc")).toBe("high");
    expect(approvalRisk("auto untrusted").untrusted).toBe(true);
    expect(approvalRisk("push ci").untrusted).toBe(false);
    expect(approvalRisk("package").icon).toBe("info");
    // Agent 的提問：低風險，原因說明核准不執行任何操作；摘要由 core 加上「<agent> asks:」開頭，假冒 FORCE PUSH 不會開頭
    expect(approvalRisk("ask", "dev asks: FORCE PUSH: replaces abc").risk).toBe("low");
    expect(approvalRisk("ask").reason).toBe("只是問你的意見，不會執行任何操作。");
  });
  it("摘要的前幾行", () => {
    expect(firstLines("a\nb\nc", 5)).toEqual({ head: "a\nb\nc", more: false });
    expect(firstLines("1\n2\n3\n4\n5\n6", 5)).toEqual({ head: "1\n2\n3\n4\n5", more: true });
    expect(firstLines("", 5)).toEqual({ head: "", more: false });
  });
  it("先到期的在前；時間讀不出來的在最後", () => {
    const a = (id: number, expires: string) => ({ id, action: "", agent: "", task_id: 0, summary: "", status: "pending", created: "", expires });
    const list = [a(1, "2026-12-05T10:00:00Z"), a(2, "x"), a(3, "2026-12-05T09:00:00Z"), a(4, "2026-12-05T09:00:00Z")];
    expect([...list].sort(byExpiry).map((x) => x.id)).toEqual([3, 4, 1, 2]);
  });
  it("決定者：你、主對話、自動；沒有人決定 (逾期) 時不寫", () => {
    expect([decidedText("user"), decidedText("auto"), decidedText("agent:lead"), decidedText(undefined), decidedText(null), decidedText("other")]).toEqual(["由你決定", "自動 (權限模式)", "主對話 lead", null, null, null]);
  });
  it("主對話的核准：30 秒倒數，過了生效時間還沒處理的不再顯示；其他通知與已處理的不算", () => {
    const at = Date.parse("2026-12-05T10:00:00.250Z");
    const n = (approval_id: number, patch: object = {}) => ({ id: approval_id, created: "2026-12-05T10:00:00.250Z", agent: "dev", kind: "parent", text: "", approval_id, approval_status: "pending", ...patch });
    const left = (now: number) => scheduledApprovals([n(1), n(2, { approval_status: "approved" }), n(3, { kind: "action" })], now);
    expect([...left(at)]).toEqual([[1, 30]]);
    expect([...left(at + 12_001)]).toEqual([[1, 18]]);
    // 瀏覽器的時鐘較慢：不超過 30
    expect([...left(at - 60_000)]).toEqual([[1, 30]]);
    expect([...left(at + 30_000)]).toEqual([[1, 0]]);
    expect(left(at + 35_000).size).toBe(0);
    // 等待的時間可設定：依通知的結尾 (摘要裡寫的不算)
    const slow = n(4, { text: "lead approved approval 4 (package): x — runs in 5 s unless you cancel\n — runs in 120 s unless you cancel" });
    expect([...scheduledApprovals([slow], at + 60_000)]).toEqual([[4, 60]]);
    expect(noticeStale(slow, at + 140_000)).toBe(false);
    expect(noticeStale(slow, at + 151_000)).toBe(true);
    // 生效的時間由 core 給 (`due_ms`)：不看文字；null 為不會自動核准
    const cut = n(5, { text: "lead approved approval 5 (gitlab comment): 結尾被切掉", due_ms: at + 300_000 });
    expect([...scheduledApprovals([cut], at + 100_000)]).toEqual([[5, 200]]);
    expect([...scheduledApprovals([cut], at - 60_000)]).toEqual([[5, 300]]);
    expect(scheduledApprovals([cut], at + 305_000).size).toBe(0);
    // 同一筆依最新的一則
    expect([...scheduledApprovals([{ ...cut, id: 9, due_ms: at + 600_000 }, cut], at + 100_000)]).toEqual([[5, 500]]);
    expect(scheduledApprovals([{ ...cut, id: 9, due_ms: null }, cut], at).size).toBe(0);
  });
  it("已處理：新的在前 (不依到期時間)", () => {
    const a = (id: number, expires: string) => ({ id, action: "", agent: "", task_id: 0, summary: "", status: "approved", created: "", expires });
    const list = [a(1, "2026-12-05T10:00:00Z"), a(7, "2026-12-01T00:00:00Z"), a(3, "x")];
    expect([...list].sort(approvalSorter(sortFor("done", null))).map((x) => x.id)).toEqual([7, 3, 1]);
    expect([...list].sort(approvalSorter(sortFor("pending", null))).map((x) => x.id)).toEqual([7, 1, 3]);
  });
});

describe("轉送", () => {
  it("只轉送 1024 以上的 port，網址固定為 127.0.0.1", () => {
    expect(forwardable(1024)).toBe(true);
    expect(forwardable(65535)).toBe(true);
    expect(forwardable(1023)).toBe(false);
    expect(forwardable(0)).toBe(false);
    expect(forwardable(65536)).toBe(false);
    expect(forwardUrl(5173)).toBe("http://127.0.0.1:5173");
    const app = { environment: "web", port: 1782, https: "app", permanent: true };
    expect([urlOf(app), forwardName(app)]).toEqual(["https://app.localhost:1782", "app.localhost"]);
    expect([urlOf({ port: 8080, https: null }), forwardName({ port: 8080 })]).toEqual(["http://127.0.0.1:8080", "8080"]);
    expect(stopBody(app)).toEqual({ port: 1782, environment: "web", https: "app", permanent: true });
    // 勾選 HTTPS 時先填的名稱：用過的、不能當名稱的留空
    expect(defaultHttpsName("web", [{ https: "app" }, {}])).toBe("web");
    expect(defaultHttpsName("web", [{ https: "web" }])).toBe("");
    expect(defaultHttpsName("web-", [])).toBe("");
    expect(forwardable(5173.5)).toBe(false);
  });
  it("期間：永久或剩餘時間", () => {
    const now = 1_000_000;
    expect(forwardPeriod({ permanent: true, until_ms: null }, now)).toBe("永久");
    expect(forwardPeriod({ permanent: true, until_ms: now + 60_000 }, now)).toBe("永久");
    expect(forwardPeriod({ permanent: false, until_ms: now + 90 * 60_000 }, now)).toBe("剩餘 1 小時 30 分");
    expect(forwardPeriod({ permanent: false, until_ms: now + 59 * 60_000 + 59_000 }, now)).toBe("剩餘 59 分");
    expect(forwardPeriod({ permanent: false, until_ms: null }, now)).toBe("永久");
  });
});

describe("稽核的 GitLab 操作", () => {
  it("summary 的欄位 (值可含空白)、事件與結果的文字、失敗的狀態碼", async () => {
    const { gitlabFields, gitlabEventText, gitlabResultLabel, isBadStatus, isGitlabEvent } = await import("../src/lib/labels");
    const f = gitlabFields("agent=main op=push task_id=3 project=g/p iid=4 result=error reason=branch is protected x=y");
    expect(f.get("agent")).toBe("main");
    expect(f.get("iid")).toBe("4");
    expect(f.get("reason")).toBe("branch is protected x=y");
    expect(gitlabFields("count=12").get("count")).toBe("12");
    // core 實際寫出的欄位 (依名稱排序，沒有值的為 null)
    const g = gitlabFields("agent=main detail=null iid=3 kind=issue op=comment project=g/p reason=null result=ok session=s1 task_id=null");
    expect(g.get("iid")).toBe("3");
    expect(g.get("kind")).toBe("issue");
    expect(["detail", "reason", "task_id"].some((k) => g.has(k))).toBe(false);
    expect(gitlabFields("op=read_mr redacted=src/a.rs:3 (glpat-); b.rs:1 (JWT) result=ok").get("redacted")).toBe("src/a.rs:3 (glpat-); b.rs:1 (JWT)");
    expect(gitlabFields("").size).toBe(0);
    expect(gitlabEventText("gitlab_api")).toBe("GitLab API");
    expect(gitlabEventText("x\u202e")).toBe("x�");
    expect(gitlabResultLabel("error")).toEqual({ text: "錯誤", tone: "bad" });
    expect(gitlabResultLabel("pending").text).toBe("待核准");
    expect(isBadStatus("200")).toBe(false);
    expect(isBadStatus("399")).toBe(false);
    expect(isBadStatus("400")).toBe(true);
    expect(isBadStatus("503")).toBe(true);
    expect(isBadStatus("abc")).toBe(true);
    expect(isBadStatus(undefined)).toBe(false);
    expect(isGitlabEvent("gitlab_api_dropped")).toBe(true);
    expect(isGitlabEvent("github_api")).toBe(true);
    expect(gitlabEventText("github_api")).toBe("GitHub API");
    for (const e of ["task", "toString", "Github_api"]) expect(isGitlabEvent(e)).toBe(false);
  });
});

describe("貼上 MR 或 Issue 的網址", () => {
  const B = "https://gitlab.example.com";
  it("辨識類型、專案與 iid", () => {
    expect(gitlabRef(`${B}/group/sub/app/-/merge_requests/41`, B)).toEqual({ kind: "mr", project: "group/sub/app", iid: "41" });
    expect(gitlabRef(`  ${B}/g/p/-/issues/7#note_3 `, `${B}/`)).toEqual({ kind: "issue", project: "g/p", iid: "7" });
    expect(gitlabRef(`${B}/g/p/-/merge_requests/41/diffs?view=x`, B)).toEqual({ kind: "mr", project: "g/p", iid: "41" });
    expect(gitlabRef("https://gl.lan:8443/a.b/c_d-e/-/issues/1", "https://gl.lan:8443")).toEqual({ kind: "issue", project: "a.b/c_d-e", iid: "1" });
  });
  it("未設定 gitlab.url 或不是它之下的網址一律拒絕", () => {
    const bad = [
      [`${B}/g/p/-/issues/1`, null],
      [`${B}/g/p/-/issues/1`, ""],
      ["https://evil.example/g/p/-/issues/1", B],
      ["https://gitlab.example.com.evil/g/p/-/issues/1", B],
      ["https://gitlab.example.comx/g/p/-/issues/1", B],
      ["https://GITLAB.example.com/g/p/-/issues/1", B],
      ["http://gitlab.example.com/g/p/-/issues/1", B],
      ["https://user@gitlab.example.com/g/p/-/issues/1", B],
      ["https://gitlab.example.com:443/g/p/-/issues/1", B],
      [`${B}/g/p/-/issues/1`, "https://x@gitlab.example.com"],
    ] as const;
    for (const [u, b] of bad) expect(typeof gitlabRef(u, b)).toBe("string");
  });
  it("不認得的格式、路徑穿越與編碼變形一律拒絕", () => {
    for (const u of [
      `${B}/g/p/-/issues/0`,
      `${B}/g/p/-/issues/12abc`,
      `${B}/g/p/-/issues/`,
      `${B}/g/p/-/pipelines/3`,
      `${B}/g/p/merge_requests/3`,
      `${B}/-/issues/3`,
      `${B}/../p/-/issues/3`,
      `${B}/g/../p/-/issues/3`,
      `${B}/g/./p/-/issues/3`,
      `${B}/g/%2e%2e/-/issues/3`,
      `${B}/g%2Fp/-/issues/3`,
      `${B}/g//p/-/issues/3`,
      `${B}/-g/p/-/issues/3`,
      `${B}/g p/-/issues/3`,
      `${B}/g/<b>x</b>/-/issues/3`,
      `${B}/g/p/-/issues/12345678901`,
    ])
      expect(typeof gitlabRef(u, B)).toBe("string");
  });
  it("看起來像網址", () => {
    expect(looksLikeUrl("https://x")).toBe(true);
    expect(looksLikeUrl(" HTTP://x")).toBe(true);
    expect(looksLikeUrl("javascript://x")).toBe(true);
    expect(looksLikeUrl("group/project")).toBe(false);
    expect(looksLikeUrl("123")).toBe(false);
  });
});

describe("任務的批次操作", () => {
  it("依序送出，第一筆失敗就停止", async () => {
    const sent: number[] = [];
    const r = await eachInOrder([1, 2, 3, 4], async (n) => {
      sent.push(n);
      if (n === 3) throw new ApiError(409, "task 3 is already done");
    });
    expect(sent).toEqual([1, 2, 3]);
    expect(r.done).toBe(2);
    expect(r.failed?.item).toBe(3);
    expect(await eachInOrder([1, 2], async () => undefined)).toEqual({ done: 2, failed: null });
  });
  it("失敗訊息說明已完成幾個與未送出的數量", () => {
    expect(batchError("取消", 2, 4, 9, new ApiError(409, "task 9 is already done"))).toBe("已取消 2 個任務；任務 #9 失敗：task 9 is already done，其餘 1 個未送出");
    expect(batchError("取消", 0, 1, 5, new Error("x"))).toBe("已取消 0 個任務；任務 #5 失敗：請求失敗");
  });
});

describe("任務的狀態篩選", () => {
  it("要我處理：未結束的提問與需要人接手的；處理中只有 claimed 而且沒有停下的", () => {
    const q = { id: 1, agent: "main", text: "?", asked: "" };
    const rows = [
      { status: "queued" }, { status: "queued", question: q }, { status: "claimed", question: q }, { status: "claimed" },
      { status: "failed", result: "needs a human: 權限不足" }, { status: "failed", result: "failed: timeout" }, { status: "cancelled", question: q }, { status: "done" },
    ];
    const hit = (s: Parameters<typeof inScope>[1]) => rows.flatMap((t, i) => (inScope(t, s) ? [i] : []));
    expect(hit("all")).toHaveLength(8);
    expect(hit("open")).toEqual([0, 1, 2, 3]);
    expect(hit("human")).toEqual([1, 2, 4]);
    expect(hit("running")).toEqual([2, 3]);
    expect(hit("failed")).toEqual([4, 5]);
    const phases = [undefined, "running", "waiting", "queued", "quota", "session", "idle", "review", "failed", "stuck"];
    expect(phases.filter((phase) => inScope({ status: "claimed", phase }, "running"))).toEqual([undefined, "running", "waiting", "queued", "quota", "session"]);
    expect(phases.every((phase) => inScope({ status: "claimed", phase }, "open"))).toBe(true);
  });
});

describe("stopBody", () => {
  it("永久轉送帶 permanent (從設定移除)，暫時的不帶；db 不帶 environment", () => {
    expect(stopBody({ port: 15173, environment: "web", db: false, permanent: false })).toEqual({ port: 15173, environment: "web" });
    expect(stopBody({ port: 15173, environment: "web", db: false, permanent: true })).toEqual({ port: 15173, environment: "web", permanent: true });
    expect(stopBody({ port: 15432, environment: "", db: true, permanent: true })).toEqual({ port: 15432, permanent: true });
  });
});
