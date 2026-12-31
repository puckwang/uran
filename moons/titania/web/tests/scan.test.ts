import { describe, expect, it } from "vitest";
import { errorText, noticeText } from "../src/lib/coreText";
import { groupEvents, noticeLines } from "../src/lib/chat";
import { checkScan, EMPTY_SCAN, formOf, heldText, marks, ruleOf, scanPlaces, scanWhy, type ScanForm } from "../src/lib/scan";

const form = (over: Partial<ScanForm>): ScanForm => ({ ...EMPTY_SCAN, name: "我的 Email", pattern: "me@example.com", ...over });

describe("內容掃描的規則", () => {
  it("送出前的檢查與 core 相同", () => {
    const rules = [ruleOf(form({ name: "公司" }))];
    expect(checkScan(form({}), null, rules)).toEqual({});
    expect(checkScan(form({ name: "公司" }), "公司", rules)).toEqual({});
    expect(checkScan(form({ name: " 公司 " }), null, rules).name).toBe("已有「公司」，請換一個名稱");
    expect(checkScan(form({ name: "不要送 ME@example.com" }), null, rules).name).toContain("Agent 看得到名稱");
    expect(checkScan(form({ name: " ", pattern: " " }), null, rules)).toEqual({ name: "請輸入名稱", pattern: "請輸入要找的文字" });
    // 字數以字元計：emoji 算一個
    expect(checkScan(form({ pattern: "😀😀😀" }), null, rules).pattern).toContain("至少 4 個");
    expect(checkScan(form({ pattern: "a.c", regex: true }), null, rules)).toEqual({});
    expect(checkScan(form({ pattern: "x".repeat(501) }), null, rules).pattern).toBe("最多 500 個字元");
    expect(checkScan(form({ except: Array.from({ length: 21 }, (_, i) => `x${i}`).join("\n") }), null, rules).except).toBe("最多 20 個");
    expect(checkScan(form({ tools: [] }), null, rules).tools).toBe("至少選一項");
  });

  it("表單與規則互換：例外去掉空行、頭尾空白與重複", () => {
    const r = ruleOf(form({ except: " a@example.com \n\nb\na@example.com", tools: ["web"], agents: ["main"], paused: true }));
    expect(r.except).toEqual(["a@example.com", "b"]);
    expect(ruleOf(formOf(r))).toEqual(r);
  });

  it("以字元的位置標出命中", () => {
    expect(marks("😀abcd。", [[1, 5]])).toEqual([
      { text: "😀", hit: false },
      { text: "abcd", hit: true },
      { text: "。", hit: false },
    ]);
    expect(marks("ab", [[0, 1], [1, 2]]).map((x) => x.hit)).toEqual([true, true]);
  });

  it("位置：規則名稱可以有引號與分隔；格式不認得時為 null", () => {
    expect(scanPlaces('rule "a\\"; b": Bash command, line 2, columns 5-18; rule "c": a.sh, lines 1-3; and 2 more')).toEqual([
      { rule: 'a"; b', at: "指令 第 2 行，第 5–18 字" },
      { rule: "c", at: "a.sh 第 1–3 行" },
      { rule: "其他", at: "還有 2 條規則" },
    ]);
    for (const bad of ["", "and 2 more", 'rule "a": x', 'rule "a": x, line 1, columns 2-3, y']) expect(scanPlaces(bad)).toBeNull();
  });

  it("通知與錯誤的文字", () => {
    expect(noticeText('main: scan blocked Bash: rule "我的 Email": Bash command, line 1, columns 7-20: curl -d [我的 Email] x', "tool_scan")).toBe("main 用 Bash 時命中掃描規則，已擋下：「我的 Email」指令 第 1 行，第 7–20 字。curl -d [我的 Email] x");
    expect(noticeText('main: scan noticed comment: rule "a": body, line 1, columns 1-4: [a]', "tool_scan")).toBe("main 用 留言 時命中掃描規則，已執行：「a」body 第 1 行，第 1–4 字。[a]");
    // 不認得的照原文
    expect(noticeText("main: scan blocked Bash: x", "tool_scan")).toBe("main: scan blocked Bash: x");
    expect(errorText('the scan rule "a" already exists')).toBe("已有「a」，請換一個名稱");
    expect(errorText('tool_scan.rules."我的": invalid regex: unclosed group')).toBe("Regex 寫法不對：unclosed group");
    expect(errorText("the rule contains a configured secret; uran already masks and blocks secrets")).toContain("已設定的 Secret");
  });
});

it("權限詢問寫出命中的規則，或沒有檢查的原因", () => {
  expect(scanWhy('rule "我的 Email": Bash command, line 1, columns 3-9')).toBe("命中掃描規則：「我的 Email」指令 第 1 行，第 3–9 字");
  expect(scanWhy("the input is too long to check against the user's scan rules")).toBe("內容掃描：內容太長，沒有檢查");
  expect(scanWhy("something else")).toBe("內容掃描：something else");
});

describe("讀到的內容", () => {
  const at = 'rule "uran:overrides": WebFetch, line 3, columns 1-30';

  it("對話中的通知：寫出內建規則的名稱與有沒有移除", () => {
    expect(noticeText(`main: scan found WebFetch: ${at}: ignore [uran:overrides]`)).toBe("main 在 WebFetch 的結果讀到疑似指示，已提醒它不要照做：「推翻指示」WebFetch 第 3 行，第 1–30 字。ignore [推翻指示]");
    expect(noticeText('main: scan removed message: rule "a": message, line 1, columns 1-4: [a]', "tool_scan")).toBe("main 在其他 Agent 的訊息讀到疑似指示，已移除：「a」message 第 1 行，第 1–4 字。[a]");
    expect(noticeText('main: scan found InstructionsLoaded: rule "a": /w/CLAUDE.md, line 1, columns 1-4: [a]')).toContain("Agent 沒有收到提醒：「a」/w/CLAUDE.md 第 1 行");
    // 不認得的照原文
    expect(noticeText("main: scan found WebFetch: x")).toBe("main: scan found WebFetch: x");
  });

  it("對外的動作要核准：通知、權限詢問都寫出原因", () => {
    const why = `it read text that looks like instructions (${at})`;
    expect(noticeText(`main: scan held ${why}`)).toBe("main 讀到疑似指示 (「推翻指示」WebFetch 第 3 行，第 1–30 字)，之後對外的動作要你核准，到對話按「解除」為止");
    expect(scanWhy(`uran: needs the user's approval because ${why}`)).toBe("讀到疑似指示 (「推翻指示」WebFetch 第 3 行，第 1–30 字)，之後對外的動作要你核准");
    expect(heldText("it read content with mcp__docs__search")).toBe("讀過 mcp__docs__search 的內容");
    expect(heldText("something else")).toBe("something else");
  });

  it("不是喚醒 Agent 的通知，👍 不標在上面", () => {
    const woke = "main stopped thread \"a\"";
    const events = [woke, `main: scan found WebFetch: ${at}: x`].map((text, i) => ({ seq: i + 1, ts_ms: 1, turn: 2, kind: "notice", text }));
    const items = groupEvents([...events, { seq: 3, ts_ms: 1, turn: 2, kind: "text", text: "👍" }] as never);
    expect(items.filter((i) => "reaction" in i).map((i) => i.seq)).toEqual([1]);
    expect(noticeLines(`main: scan held it read content with WebFetch`)).toHaveLength(1);
  });

  it("規則改成檢查讀到的內容時不選工具", () => {
    const f = form({ results: true, tools: [] });
    expect(checkScan(f, null, [])).toEqual({});
    expect(ruleOf(f)).toMatchObject({ results: true, tools: null });
  });
});
