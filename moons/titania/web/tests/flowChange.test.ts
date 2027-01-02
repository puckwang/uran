import { describe, expect, it } from "vitest";
import approvals from "./fixtures/approvals.json?raw";
import samples from "./fixtures/flow_changes.json?raw";
import { approvalRisk } from "../src/lib/approvals";
import { approveStep, parseApproval } from "../src/lib/approvalText";
import { noticeText } from "../src/lib/coreText";
import { changeLines, changeText, items, loosenText } from "../src/lib/flowChange";
import { patchNode, template } from "../src/lib/flows";

/** core 產生的樣本 (core/src/flow_edit.rs 的測試比對同一份檔案) */
const all = JSON.parse(samples) as string[];
const rows = (JSON.parse(approvals) as { action: string; agent: string; summary: string }[]).filter((r) => r.action === "edit flow");

describe("流程改了什麼", () => {
  it("core 的每一種格式都有中文", () => {
    const raw = all.filter((s) => changeLines(s) === s && loosenText(s) === s);
    expect(raw).toEqual([]);
    for (const s of all) expect(changeLines(s) === s ? loosenText(s) : changeLines(s)).not.toMatch(/\b(step|the|was|runs|flow)\b/);
  });

  it.each([
    ['step "DEV" is done by dev, ops (was you)', "「DEV」改由 dev、ops 做 (原本是你)"],
    ['step "DEV" is done by you (was dev)', "「DEV」改由你做 (原本是 dev)"],
    ['added step "Test" by you', "新增「Test」，由你做"],
    ['connected "DEV" → the end on "stuck"', "加上連線「DEV」→結束 (「stuck」時)"],
    ['disconnected "ME" → "SHIP" when you send it back', "拿掉連線「ME」→「SHIP」 (你退回時)"],
    ['step "DEV" has the results "a, b", "c" (was none)', "「DEV」的結果：「a, b」、「c」 (原本：沒有)"],
    ['renamed step "PLAN" to "a \\"b\\"; c"', '「PLAN」改名為「"a \\"b\\"; c"」'],
    ["something new", "something new"],
  ])("%s", (core, shown) => expect(changeText(core)).toBe(shown));

  it("引號裡的分隔不拆開", () => {
    expect(items('a "x; y"; b; c "\\"; z"')).toEqual(['a "x; y"', "b", 'c "\\"; z"']);
  });

  it("步驟的文字照原文，不翻譯裡面像說明的字", () => {
    expect(changeLines('step "A" does something else:\n> starts at "B"')).toBe('「A」要做的事改了：\n> starts at "B"');
  });

  it("通知", () => {
    expect(noticeText('dev changed the flow "標準": step "a; b" does something else; starts at "x"; and 3 more', "flow_edit")).toBe("dev 改了流程「標準」：「a; b」要做的事改了；第一步改為「x」；還有 3 項");
    expect(noticeText('dev changed run 5 of the flow "標準": starts at "x"', "flow_edit")).toBe("dev 改了執行中的流程「標準」：第一步改為「x」");
    // 流程名稱裡假的分隔
    expect(noticeText('dev changed the flow "a\\": starts at \\"b": starts at "x"', "flow_edit")).toBe('dev 改了流程「"a\\": starts at \\"b"」：第一步改為「x」');
  });
});

describe("核准改流程", () => {
  it("放寬寫在警告，步驟名稱與原因裡假的分隔不拆開", () => {
    expect(parseApproval(rows[0]!)).toEqual({
      lead: "改這一次執行的流程「標準開發」",
      warnings: ["會多一個 Agent：ops", "會改到由你做的步驟「a; reason: b」"],
      fields: [{ label: "原因", value: "要先部署到測試環境", written: true }],
      body: { label: "改了什麼", text: "新增「部署」，由 ops 做：\n> 部署到測試環境\n> reason: x\n加上連線「實作」→「部署」" },
    });
    expect(parseApproval(rows[1]!)).toEqual({
      lead: '新增流程「"a \\"b\\"; LOOSENS: c"」',
      warnings: [],
      fields: [{ label: "原因", value: "x; reason: y", written: true }],
      steps: [{ name: "A", who: null, next: false }],
      body: { label: "改了什麼", text: "新增「A」，由你做" },
    });
  });

  it("回顧提出的：列出步驟與根據的對話，步驟文字裡假的不算", () => {
    const p = parseApproval(rows[2]!)!;
    expect(p.warnings).toEqual([]);
    expect(p.steps).toEqual([
      { name: "寫計畫", who: "planner", next: true },
      { name: "確認計畫", who: null, next: true },
      { name: "實作", who: "dev", next: false },
    ]);
    expect(p.chats!.map((c) => c.title)).toEqual(["登入逾時", '"匯出 \\"CSV\\""', "通知設定"]);
    expect(p.chats![0]!.id).toBe("0f8fad5b-d9cb-469f-a165-70867728950e");
    expect(p.body!.text).toContain('> seen in chat x "假的"');
    expect(p.body!.text.endsWith("每步最多做 3 次")).toBe(true);
  });

  it("動到由你做的步驟為高風險，要另外確認；沒看過的放寬照原文顯示", () => {
    expect(approveStep(rows[0]!, false)).toBe("confirm");
    expect(approvalRisk(rows[1]!.action, rows[1]!.summary).risk).toBe("medium");
    const s = 'main asks to change the flow "x"; LOOSENS: does a new thing; reason: y\nstarts at "z"';
    expect(parseApproval({ action: "edit flow", agent: "main", summary: s })).toMatchObject({ lead: "改流程「x」", warnings: ["does a new thing"] });
    // 沒有說放寬了什麼的不是 core 產生的
    expect(parseApproval({ action: "edit flow", agent: "main", summary: 'main asks to change the flow "x"; reason: y\nstarts at "z"' })).toBeNull();
  });
});

it("步驟改由你做時，不再能改流程", () => {
  const d = patchNode(template("standard", ["main"]), "dev", { edits: true });
  expect(d.nodes.find((n) => n.id === "dev")!.edits).toBe(true);
  expect(patchNode(d, "dev", { agents: [] }).nodes.find((n) => n.id === "dev")).not.toHaveProperty("edits");
});
