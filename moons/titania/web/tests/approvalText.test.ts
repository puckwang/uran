import { describe, expect, it } from "vitest";
import fixtures from "./fixtures/approvals.json?raw";
import { approvalRisk } from "../src/lib/approvals";
import { approvalLine, approveStep, batchable, needsReading, parseApproval, shortenedNote } from "../src/lib/approvalText";
import { parseTidy } from "../src/lib/tidyLessons";

/** core 產生的樣本 (core/src/approval_text.rs 的測試比對同一份檔案) */
const rows = JSON.parse(fixtures) as { action: string; agent: string; summary: string }[];
const of = (summary: string, action = "gitlab comment", agent = "main") => parseApproval({ action, agent, summary });
const find = (part: string) => rows.find((r) => r.summary.includes(part))!;
const SHA = "0123456789abcdef0123456789abcdef01234567";

describe("核准摘要 → 欄位", () => {
  it("core 的每一種格式都認得；標題與描述分不清的例外", () => {
    const unknown = rows.filter((r) => parseApproval(r) === null).map((r) => r.summary);
    expect(unknown).toEqual(["main wants to open a merge request in group/app from uran/fix to the default branch: a; description: 假的; description: 真的"]);
    expect(rows.length).toBeGreaterThan(30);
  });

  it("檢討：全文顯示，假的分隔不拆開；太長時有警告", () => {
    expect(parseApproval(find("修改前先重讀檔案"))).toEqual({
      lead: "以後都照這條檢討做",
      warnings: [],
      fields: [{ label: "檢討", value: "修改前先重讀檔案", written: true }],
      body: { label: "原因", text: "同一個檔案改了 4 次都失敗: 其他程式也在改" },
    });
    const long = parseApproval(find("they grow to"))!;
    expect(long.fields[0]!.value).toBe("先用 Glob: 縮小範圍; reason: 假的");
    expect(long.warnings).toEqual(["自我檢討會增加到 4321 個字，每個 session 都會讀：建議先整理"]);
    // 檢討裡假的長度是內文，不是警告
    expect(of("main proposes a lesson for all its later sessions: x (they grow to 1 characters): y\nreason: z", "lesson")!.warnings).toEqual([]);
  });

  it("整理檢討：留下幾則與改掉原有內容的警告", () => {
    expect(parseApproval(find("move 5 of its 6"))).toEqual({
      lead: "把 5 則檢討整理到 CLAUDE.md",
      warnings: ["會刪掉或改寫 CLAUDE.md 原有的 2 行"],
      fields: [{ label: "留下", value: "1 則檢討" }],
      body: { label: "說明", text: "合併重複的; 留下的 1 則只和目前的任務有關" },
    });
    expect(parseApproval(find("move 1 of its 1"))).toMatchObject({ warnings: [], fields: [] });
  });

  it("整理檢討的全文：拆成檢討與差異；不合格式的不拆", () => {
    expect(parseTidy("* 一\n* @@ 2\n@@ 3\n--x\n++y\n+\n@@ 9\n-* z\n")).toEqual({
      lessons: ["一", "@@ 2"],
      hunks: [
        { line: 3, old: ["-x"], new: ["+y", ""] },
        { line: 9, old: ["* z"], new: [] },
      ],
    });
    for (const bad of ["", "* 一", "@@ 1\n+x\n", "* 一\nx\n", "* 一\n+x\n"]) expect(parseTidy(bad), bad).toBeNull();
  });

  it("設定變更：值裡假的分隔不拆開；放寬有警告，全域清單寫在說明", () => {
    expect(parseApproval(find("max_changed_files"))).toEqual({
      lead: "修改設定 gitlab.mr.max_changed_files",
      warnings: ["核准後 bot 在 GitLab 能讀取或發出的內容會變多"],
      fields: [
        { label: "目前", value: "100", code: true },
        { label: "改成", value: "200", code: true },
      ],
      body: { label: "原因", text: "有 150 個檔案; reason: 太多" },
    });
    // 還沒有中文的照原文列出
    expect(of("main asks to change the setting x.y from 1 to 2; LOOSENS: does a new thing; reason: z", "setting")!.warnings).toEqual(["核准後會放寬限制：does a new thing"]);
    const fake = find("comment_prefix");
    expect(parseApproval(fake)).toMatchObject({
      warnings: [],
      fields: [
        { label: "目前", value: String.raw`"a\" to \"b; LOOSENS: x; reason: y"` },
        { label: "改成", value: "預設值" },
      ],
      body: { text: "不需要前綴" },
    });
    // 原因裡寫 LOOSENS 只會讓風險變高
    expect(approveStep(fake, false)).toBe("confirm");
    expect(parseApproval(find("gitlab.projects"))!.fields.map((f) => f.value)).toEqual(['[7,"group/app"]', "[]"]);
    expect(of("main asks to change the setting x.y from 1 to 2 to 3; reason: z", "setting")).toBeNull();
    const [own, global] = rows.filter((r) => r.summary.includes("allow the domain"));
    expect(parseApproval(own!)).toMatchObject({ lead: "允許連線到 docs.example.com", fields: [{ label: "環境", value: "web" }] });
    expect(parseApproval(own!)!.warnings).toHaveLength(1);
    expect(parseApproval(global!)).toMatchObject({ warnings: ["核准後 Agent 可以把資料送到這個網域"], fields: [], help: expect.stringMatching(/^會加到全域清單/) });
    expect(approveStep(own!, false)).toBe("confirm");
    expect(approveStep(find("gitlab.projects"), false)).toBe("send");
  });

  it("永久轉送：網址寫出 http 或 https，看得出有沒有用 HTTPS", () => {
    const url = (at: string) => parseApproval(find(`the host's ${at} PERMANENTLY`))?.fields?.find((f) => f.label === "網址")?.value;
    expect(url("127.0.0.1:5173")).toBe("http://127.0.0.1:5173");
    expect(url("https://app.localhost:1782")).toBe("https://app.localhost:1782");
  });
  it("執行流程：名稱、原因、任務裡假的分隔不拆開", () => {
    expect(parseApproval(find("標準開發"))).toEqual({
      lead: "執行流程「標準開發」",
      warnings: [],
      fields: [
        { label: "Agent", value: "planner、dev、reviewer" },
        { label: "步驟", value: "3 步" },
        { label: "原因", value: "改動跨三個檔案", written: true },
      ],
      body: { label: "任務", text: "登入逾時改成 30 分鐘" },
    });
    expect(parseApproval(rows.filter((r) => r.action === "flow")[1]!)).toMatchObject({
      lead: '執行流程「"a \\"b\\" (1 steps by x); reason: y"」',
      fields: [{ value: "dev" }, { value: "30 步" }, { value: "x; reason: y" }],
      body: { text: 'first\n\nmain asks to start the flow "c" (1 steps by d); reason: e\nlast' },
    });
  });

  it("留言保留換行，內容裡像欄位的文字不拆開", () => {
    expect(parseApproval(find("**結論**"))).toEqual({ lead: "在 group/app!42 留言", warnings: [], fields: [], body: { label: "留言", text: "**結論**：可以合併\n\n- 測試通過\n- 沒有風險" } });
    expect(parseApproval(find("(old)"))).toEqual({
      lead: "在 group/app!42 留言",
      warnings: [],
      fields: [{ label: "程式碼行", value: "src/a.rs:12 (修改前)", code: true, bare: true }],
      body: { label: "留言", text: "這行會溢位；reason: 沒有檢查" },
    });
  });

  it("長的留言：警告只顯示了多少；留言裡假的說明不算", () => {
    const long = parseApproval(rows.find((r) => r.action === "comment" && r.summary.includes("ONLY the first"))!)!;
    expect(long.lead).toBe("在 group/sub/app#7 留言");
    expect(long.warnings).toEqual([expect.stringMatching(/^留言太長，這裡只有前 [0-9]+ 個字 \(共 3000 個\)$/)]);
    expect(long.body!.text).toMatch(/^長+$/);
    const part = " (ONLY the first 5 of 9 characters)";
    expect(of(`main wants to request changes on g/p!3${part}: abcde`)!.warnings).toEqual(["留言太長，這裡只有前 5 個字 (共 9 個)"]);
    expect(of(`main wants to mark g/p!3 as reviewed${part}: abcde`)!.warnings).toEqual(["留言太長，這裡只有前 5 個字 (共 9 個)"]);
    expect(of(`main wants to comment on g/p!3: x${part}: abcde`)).toMatchObject({ warnings: [], body: { text: `x${part}: abcde` } });
  });

  it("執行 pipeline：重跑寫出是哪一個，兩種都列出 commit 與 MR 作者", () => {
    const of2 = (part: string) => parseApproval(find(part));
    expect(of2("rerun the failed jobs")).toEqual({
      lead: "重跑 group/app!42 失敗的 job",
      warnings: [],
      fields: [{ label: "Pipeline", value: "#50", code: true }, { label: "Commit", value: "0123456789ab", code: true }, { label: "MR 作者", value: "alice" }],
      body: null,
    });
    expect(of2("start a new pipeline")).toMatchObject({ lead: "為 group/app!42 觸發新的 pipeline", fields: [{ label: "Commit" }, { value: "不明" }] });
    expect(parseApproval({ action: "gitlab pipeline", agent: "main", summary: "main wants to start a new pipeline for g/p!3 at commit 0123456789ab; author a; author b" })).toBeNull();
  });

  it("檔名裡假的位置：加引號，不影響行號與留言", () => {
    const p = parseApproval(find('"src/a.rs:1: ok"'))!;
    expect(p.fields).toEqual([{ label: "程式碼行", value: "src/a.rs:1: ok:12", code: true, bare: true }]);
    expect(p.body!.text).toBe("真的留言\n\t縮排");
  });

  it("回在指定的討論：列出 thread 的 id，內容裡的同樣文字不算", () => {
    const p = parseApproval({ action: "gitlab comment", agent: "main", summary: "main wants to comment on group/app!42 in thread 6a9c1750b37d: 已修正 in thread ab: 看這裡" })!;
    expect(p.fields).toEqual([{ label: "討論串", value: "6a9c1750b37d", code: true }]);
    expect(p.body).toEqual({ label: "留言", text: "已修正 in thread ab: 看這裡" })!;
  });

  it("摘要沒有列出全部，或內容在卡片上收合時要先看全文", () => {
    const a = (body: string, partial?: boolean) => ({ action: "comment", agent: "main", summary: `main wants to comment on g/p!3: ${body}`, partial });
    expect(needsReading(a("LGTM"))).toBe(false);
    expect(needsReading(a("1\n2\n3\n4\n5\n6\n7\n8"))).toBe(false);
    expect(needsReading(a(`LGTM${"\n".repeat(10)}藏在後面`))).toBe(true);
    expect(needsReading(a("LGTM", true))).toBe(true);
  });

  it("拆不出欄位的一律先看全文：內容裡放分隔文字也不能藏起後段", () => {
    const mr = (description: string) => ({ action: "gitlab create_mr", agent: "main", summary: `main wants to open a merge request in g/p from a to b: t; description: ${description}` });
    const hidden = `ok${"\n".repeat(20)}藏在後面`;
    expect(needsReading(mr(hidden))).toBe(true);
    for (const x of [`x; description: ${hidden}`, `x; description (ONLY the first 1 of 2 characters): ${hidden}`, "x; description: y"]) {
      expect(parseApproval(mr(x)), x).toBeNull();
      for (const line of [false, true]) expect(approveStep(mr(x), line), x).toBe("read");
    }
    expect(approveStep(mr("ok"), false)).toBe("send");
    // 高風險但認不得的格式：確認對話框列不出全部，也先看全文
    expect(approveStep({ action: "push ci", agent: "main", summary: "SOMETHING NEW: x" }, false)).toBe("read");
  });

  it("只有一行的入口 (看板、總覽)：不直接送出，沒有內容的高風險用確認對話框", () => {
    const a = (summary: string, action = "comment") => ({ action, agent: "main", summary });
    const comment = a(`main wants to comment on g/p!3: ${"長".repeat(1500)}`);
    expect([approveStep(comment, false), approveStep(comment, true)]).toEqual(["send", "read"]);
    const claim = a("main wants to take task 12 (很長的標題): it is not assigned to it", "claim");
    expect([approveStep(claim, false), approveStep(claim, true)]).toEqual(["send", "read"]);
    const push = a(`push fix (${SHA}) to g/p: 1 commit`, "push ci");
    expect([approveStep(push, false), approveStep(push, true)]).toEqual(["confirm", "confirm"]);
    // 高風險而有內容：確認對話框不列內容，先看全文
    expect([approveStep(find("PERMANENTLY"), false), approveStep(find("PERMANENTLY"), true)]).toEqual(["confirm", "read"]);
    expect(approveStep(a("main proposes a reply on g/p!3", "reply"), true)).toBe("reply");
  });

  it("batchable：一次核准不含要看全文、回覆、高風險與主對話正在代核准的", () => {
    const COMMENT = "main wants to comment on g/p!3: LGTM";
    const a = (id: number, action: string, summary: string, more = {}) => ({ id, action, agent: "main", summary, ...more });
    const ok = a(1, "comment", COMMENT);
    const rows = [ok, a(2, "comment", COMMENT, { partial: true }), a(3, "reply", COMMENT), a(4, "push ci", "SOMETHING NEW: x"), a(5, "comment", COMMENT)];
    for (const r of rows.slice(1, 4)) expect(approveStep(r, false)).not.toBe("send");
    expect(batchable(rows, (r) => r.id === 5)).toEqual([ok]);
  });

  it("GitHub：公開的 repo 有警告而且要確認；標題或描述裡假的 PUBLIC 不算，也拿不掉真的", () => {
    const pr = (open: string, title: string, d = "d") => ({ action: "github create_mr", agent: "main", summary: `main wants to open a ${open}merge request in github:o/r from a to b: ${title}; description: ${d}` });
    const open = parseApproval(pr("PUBLIC ", "t"))!;
    expect(open).toMatchObject({ lead: "在 github:o/r 開 PR", warnings: ["公開的 repo：送出後所有人都看得到"] });
    expect(approvalRisk("github create_mr", pr("PUBLIC ", "t").summary).risk).toBe("high");
    expect(approveStep(pr("PUBLIC ", "t"), false)).toBe("confirm");
    const fake = pr("", "PUBLIC merge request in github:o/r");
    expect(parseApproval(fake)!.warnings).toEqual([]);
    expect(approvalRisk("github create_mr", fake.summary).risk).toBe("medium");
    const push = (s: string) => parseApproval({ action: "push ci", agent: "main", summary: `${s}push fix (${SHA}) to github:o/r: 1 commit` })!;
    expect(push("PUBLIC REPOSITORY: anyone can read what is pushed; ")).toMatchObject({ lead: "Push 到 github:o/r", warnings: ["公開的 repo：推上去的內容所有人都看得到"] });
    expect(push("OTHER'S MR: pushes to the source branch of github:o/r!3 opened by @renovate[bot]; ").warnings).toEqual(["會推到別人的 MR：github:o/r!3 (@renovate[bot] 開的)"]);
    expect(parseApproval({ action: "push ci", agent: "main", summary: `push fix (${SHA}) to github:o/r: 1 commit, changes 1 CI file (compared with the branch on GitHub, 0123456789ab): ".github/workflows/a.yml"` })).toBeNull();
    expect(parseApproval({ action: "push ci", agent: "main", summary: `push fix (${SHA}) to github:o/r: 1 commit, changes 1 CI file (compared with the branch on GitHub, 0123456789ab); CI config: ".github/workflows/a.yml"` })!.fields).toContainEqual({ label: "CI 比對基準", value: "GitHub 上的這個分支 (0123456789ab)" });
  });

  it("開 MR：標題、分支、描述；描述沒有全部顯示時警告", () => {
    expect(parseApproval(find("## 原因"))).toEqual({
      lead: "在 group/app 開 MR",
      warnings: [],
      fields: [
        { label: "標題", value: "修正登入", written: true },
        { label: "分支", value: "uran/fix → main", code: true, bare: true },
      ],
      body: { label: "描述", text: "## 原因\n\n逾時沒有重試" },
    });
    expect(parseApproval(find("description (ONLY the first"))!.warnings).toEqual([expect.stringMatching(/^描述太長，這裡只有前 [0-9]+ 個字 \(共 3000 個\)$/)]);
  });

  it("push：每個原因都列為警告，CI 檔案逐一列出，沒列完時警告", () => {
    expect(parseApproval(find("FORCE PUSH"))!.warnings).toEqual([
      "推送很大：超過 50 個 commit 或 50 MB (約 120 MB)",
      "會推到別人的 MR：group/app!42 (@alice 開的)",
      "會覆寫 0123456789ab，它之後的 commit 會不見",
    ]);
    // Force push 寫在標題 (前面還有其他原因時也是)
    expect(parseApproval(find("FORCE PUSH"))!.lead).toMatch(/^Force push 到 /);
    expect(parseApproval(find("FIRST PUSH"))!.lead).toMatch(/^Push 到 /);
    expect(parseApproval(find("FIRST PUSH"))!.warnings).toHaveLength(2);
    const ci = parseApproval(find("changes 3 CI files"))!;
    expect(ci.lead).toBe("Push 到 group/app，改到 3 個 CI 檔案");
    expect(ci.warnings).toEqual([]);
    expect(ci.fields[2]).toEqual({ label: "CI 比對基準", value: "與預設分支的 merge base (0123456789ab)" });
    expect(parseApproval({ ...find("changes 3 CI files"), summary: find("changes 3 CI files").summary.replace("the merge base with", "something of") })).toBeNull();
    expect(parseApproval(find("NOT FULLY SCANNED"))!.warnings).toEqual([
      "會覆寫 0123456789ab，它之後的 commit 會不見",
      "3 個 commit 無法檢查秘密：0123456789ab (不是 UTF-8)、ba9876543210 (header 讀不懂)、還有 1 個",
    ]);
    expect(parseApproval(find("CONFIGURED SECRET"))!.warnings).toEqual([
      '有 5 處和 uran 設定的秘密相同，核准後會推送出去，確定是誤判才核准："src/a b.rs":12 (最後的內容)、"x\\"; y":3 (commit 0123456789ab)、commit 訊息或作者 (commit 0123456789ab)、(路徑含秘密，不顯示) (merge commit ba9876543210)、還有 1 處',
    ]);
    // 檔名裡假的分隔文字留在引號內，不會少列一處
    const fake = parseApproval({ ...find("CONFIGURED SECRET"), summary: find("CONFIGURED SECRET").summary.replace("src/a b.rs", "a (final changes), message or author; push x") })!;
    expect(fake.warnings[0]).toContain('"a (final changes), message or author; push x":12 (最後的內容)、');
    expect(ci.fields.slice(3).flatMap((f) => f.value.split("\n"))).toEqual([".gitlab-ci.yml", ".gitlab/build.yml", "other.gitlab-ci.yml"]);
    const cut = parseApproval(find("changes 33 CI files"))!;
    const listed = cut.fields.slice(2).flatMap((f) => f.value.split("\n")).length;
    expect(cut.warnings).toEqual([`還有 ${33 - listed} 個 CI 檔案沒列出來`]);
  });

  it("push：套件檢查；惡意套件與 AGPL 是警告，其他是欄位", () => {
    const p = parseApproval(find("PACKAGES: NEEDS APPROVAL"))!;
    expect(p.lead).toBe("Push 到 group/app");
    expect(p.warnings).toEqual(["有已知的惡意套件", "有 AGPL 或 GPL 授權的套件，用在產品裡可能要公開原始碼"]);
    expect(p.fields.slice(2)).toEqual([
      { label: "套件檢查", value: "改了 9 個、6 個要注意、2 個原本就有漏洞、1 個可能是私有套件，只比對漏洞，沒有上網查授權等資料" },
      { label: "沒檢查到的", value: "web/yarn.lock: too large\n漏洞資料是 4 天前的\n1 個套件沒有查完" },
      {
        label: "要注意的套件",
        value: [
          "npm axios@1.14.1：惡意套件 MAL-2026-1、1 個已知漏洞 (最高：嚴重)、同一版的 hash 變了、registry 上找不到、查不到授權",
          "npm @a/b@1.0.0 (原本是 0.9.0)：授權 AGPL-3.0-only、原本的授權是 MIT、1 天前發佈、安裝時會執行腳本、由 app 帶入、只在開發時用",
          "a/ b.lock：與 package.json 不一致：x y、從 https://evil.example/x 下載",
          "PyPI z@2：2 個已知漏洞 (最高：低)、從 https://evil.example/z 下載、hash 與 registry 上的不同、不認得的授權 Weird [x]",
          "npm @corp/q@1：1 個已知漏洞 (最高：高)、私有套件，沒有上網查授權等資料",
          "npm p@1：查不到授權、沒有查完",
        ].join("\n"),
      },
      { label: "授權", value: "查不到 2、AGPL-3.0-only 1、Weird [x] 1" },
    ]);
    const failed = parseApproval(find("PACKAGES: not checked"))!;
    expect(failed.warnings).toEqual(["沒有檢查套件，不知道有沒有問題"]);
    expect(failed.fields.map((f) => f.label)).toEqual(["分支", "Commit", "套件檢查", "自動掃描"]);
    const many = parseApproval(find("PACKAGES: 12 changed"))!;
    expect(many.warnings).toEqual([]);
    expect(many.fields.find((f) => f.label === "要注意的套件")!.value.split("\n").at(-1)).toBe("還有 4 個");
    // 只有查不到授權也要核准時
    const s = find("PACKAGES: 12 changed");
    expect(parseApproval({ ...s, summary: s.summary.replace("PACKAGES: ", "PACKAGES: NEEDS APPROVAL: ") })!.warnings).toEqual(["有套件的授權要你核准，或沒有查到授權"]);
    // 不認得的格式：顯示原文
    expect(parseApproval({ ...s, summary: s.summary.replace(" to check", " to look at") })).toBeNull();
  });

  it("push：自動掃描的結果是欄位，只有外送環境變數是警告；檔名裡的假分隔不影響", () => {
    const p = parseApproval(find("STATIC SCAN: exfil"))!;
    expect(p.warnings).toEqual(["有程式讀環境變數並送到外部，可能外洩 token"]);
    expect(p.lead).toBe("Push 到 group/app");
    expect(p.help).toContain("不一定有問題");
    expect(p.fields.slice(2)).toEqual([
      { label: "自動掃描", value: "把環境變數送到外部 1 處、安裝或建置時執行的外部內容 1 處、寫死的秘密 2 處、動態執行程式碼 1 處、測試程式 3 處、1 個檔案沒有掃描、略過 2 個官方函式庫或 Office 檔" },
      { label: "掃描到的位置", value: 'src/a.ts:4 (把環境變數送到外部)\npackage.json:7 (安裝或建置時執行的外部內容)\n"a\\"; b (eval).ts":12 (寫死的秘密)\n還有 2 處', code: true },
    ]);
    const clean = parseApproval(find("STATIC SCAN: nothing found"))!;
    expect(clean.lead).toMatch(/^Force push 到 /);
    expect(clean.warnings).toHaveLength(1);
    expect(clean.help).toBeUndefined();
    expect(clean.fields.at(-1)).toEqual({ label: "自動掃描", value: "沒有要注意的地方" });
    expect(parseApproval(find("STATIC SCAN: not scanned"))!.fields.at(-1)).toEqual({ label: "自動掃描", value: "沒有掃描 (timed out after 30 s)" });
    const s = find("STATIC SCAN: exfil");
    const ai = parseApproval({ ...s, summary: s.summary.replace("supply 1", "prompt 1").replace("secret 2", "agent 2") })!;
    expect(parseApproval({ ...s, summary: s.summary.replace("exfil 1, ", "") })!.warnings).toEqual([]);
    expect(ai.fields[2]!.value).toContain("寫給 AI 的指示 1 處、AI 的設定檔有異動 2 處");
    // 不認得的類別、多出來的文字：顯示原文，不當成沒找到
    for (const [a, b] of [["supply 1", "other 1"], ["; push fix", "; ok; push fix"]] as const) {
      expect(parseApproval({ ...s, summary: s.summary.replace(a, b) })).toBeNull();
    }
  });

  it("相關 MR：全部列出並標示，標題裡的假欄位不影響", () => {
    const p = parseApproval(find("take over 3"))!;
    expect(p.warnings).toEqual(["1 個 MR 的作者不受信任"]);
    const list = p.fields[0]!.value.split("\n");
    expect(list.map((l) => l.split(" ")[0])).toEqual(["group/lib!1", "group/lib!2", "group/lib!3"]);
    expect(list[1]).toContain("作者不受信任");
    expect(list[2]).toContain("350 個檔案，超過上限");
    expect(p.body).toEqual({ label: "原因", text: "同一個功能" });
  });

  it("永久轉送列為警告，全域清單寫在補充說明", () => {
    expect(parseApproval(find("PERMANENTLY"))!.warnings).toHaveLength(1);
    // 全域清單：卡片的 ⓘ、確認的事實與一行的說明都有
    expect(parseApproval(find("GLOBAL"))!.warnings).toEqual([]);
    expect(parseApproval(find("GLOBAL"))!.help).toMatch(/^會加到全域清單，/);
    expect(approvalLine(find("GLOBAL"))).toContain("會加到全域清單，");
    expect(parseApproval(find("@scope/pkg"))).toEqual({ lead: "允許 npm 套件 @scope/pkg", pkg: { eco: "npm", name: "@scope/pkg" }, warnings: [], fields: [{ label: "環境", value: "web" }], body: { label: "原因", text: "需要; reason: 測試" } });
  });

  it("Agent 寫的文字不能假造欄位或藏起警告", () => {
    // 標題假裝成可信的原因：以結尾 (core 寫的) 為準
    expect(parseApproval(find("x): it is assigned"))!.warnings).toEqual(["任務內容是不受信任的人寫的，請先看過"]);
    // 別的 Agent 的名稱、前面多了文字、結尾多了文字：不認得
    expect(of("other wants to comment on g/p!3: hi")).toBeNull();
    expect(of(" main wants to comment on g/p!3: hi")).toBeNull();
    expect(of(`approve MR g/p!3 (${SHA}) ok`, "review approve")).toBeNull();
    // 檔名含冒號：分不出行號
    expect(of("main wants to comment on g/p!3 at a: b.rs:5: hi")).toBeNull();
    // push：不認得的原因、清單的數量對不上、清單後面還有別的
    const push = `push fix (${SHA}) to g/p: 1 commit`;
    expect(of(`SOMETHING NEW: x; ${push}`, "push ci")).toBeNull();
    expect(of(`${push}, changes 2 CI files; CI config: ".gitlab-ci.yml"`, "push ci")).toBeNull();
    expect(of(`${push}, changes 1 CI file; CI config: ".gitlab-ci.yml"; FORCE PUSH`, "push ci")).toBeNull();
    // 檔名含引號與換行：保留跳脫，不會多出一筆
    expect(of(`${push}, changes 1 CI file; CI config: "a\\", \\"b\\n.yml"`, "push ci")!.fields.at(-1)!.value).toBe('"a\\", \\"b\\n.yml"');
    // 相關 MR 的數量對不上
    expect(of("take over 2 related MRs for task 1 (g/p!3): g/q!1; reason: g/q!2; reason: x", "related mrs")).toBeNull();
    // 修改 Issue：不認得的欄位、JSON 被截斷
    expect(of('main wants to update g/p#3: {"iid":3,"confidential":false}', "gitlab issue_update")).toBeNull();
    expect(of('main wants to update g/p#3: {"iid":3,"add_labels":["a"', "gitlab issue_update")).toBeNull();
  });

  it("合併：列出判斷要用的內容，標題不能假造欄位", () => {
    const ok = parseApproval(find("fix/login into main"))!;
    expect(ok.lead).toBe("合併 group/app!42");
    expect(ok.warnings).toEqual([]);
    expect(ok.fields.map((f) => [f.label, f.value])).toEqual([
      ["標題", "修正登入逾時"],
      ["分支", "fix/login → main"],
      ["Commit", SHA.slice(0, 12)],
      ["Pipeline", "成功"],
      ["未解決的討論", "0"],
      ["核准數", "2"],
      ["合併方式", "保留 commit、刪除來源分支"],
    ]);
    const bad = parseApproval(find("into release/1.0"))!;
    expect(bad.warnings).toEqual(["這個 commit 沒有跑 pipeline", "還有 500+ 個未解決的討論", "還需要 1 個核准"]);
    expect(bad.fields[0]).toEqual({ label: "標題", value: "x; pipeline: success; title: y", written: true });
    // 分支名稱含空白、欄位少了：不認得，顯示原文
    const s = `main wants to merge g/p!3 from a into b (${SHA}); pipeline: success; unresolved threads: 0; approvals: 0 (0 more required); squash: no; delete source branch: no; title: t`;
    expect(of(s, "gitlab merge")).not.toBeNull();
    expect(of(s.replace("from a into", "from a\u3000x into"), "gitlab merge")).toBeNull();
    expect(of(s.replace("; squash: no", ""), "gitlab merge")).toBeNull();
  });

  it("舊格式與其他動作顯示原文", () => {
    expect(of(`approve MR !3 (${SHA}) in g/p`, "review approve")).toBeNull();
    expect(of("", "push")).toBeNull();
  });

  it("縮短的摘要說明只顯示多少", () => {
    const s = `ONLY the first 200 of 1800 characters (all: uran approval list): main wants to comment on g/p!3: ${"x".repeat(160)}`;
    expect(of(s)).toBeNull();
    expect(shortenedNote(s)).toBe("待核准的太多，這裡只有前 200 個字 (共 1800 個)");
    expect(shortenedNote("main wants to comment on g/p!3: ONLY the first 1 of 2 characters (all: uran approval list): x")).toBeNull();
  });

  it("一行的說明：警告在前，沒有換行；認不得時為第一行", () => {
    expect(approvalLine(find("**結論**"))).toBe("在 group/app!42 留言：**結論**：可以合併 - 測試通過 - 沒有風險");
    expect(approvalLine(find("FIRST PUSH"))).toMatch(/^⚠ 空專案的第一次推送/);
    expect(approvalLine({ action: "x", agent: "main", summary: "第一行\n第二行" })).toBe("第一行 …");
  });
});
