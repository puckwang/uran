// 核准摘要 (core 的 approval_text.rs) → 畫面上的說明、警告、欄位與內容。
// 摘要裡有 agent 寫的文字，所以只認從頭到尾符合固定格式的；分隔不只出現一次、看不出界線，或格式不認得時回傳 null，畫面顯示原文。
// 樣本 tests/fixtures/approvals.json 由 core 的測試產生，格式改變時兩邊的測試都會失敗。

import { approvalRisk, firstLines } from "./approvals";
import { kindLabel } from "./envComponents";

export interface ApprovalField {
  label: string;
  value: string;
  /** 路徑、分支等以等寬字顯示 */
  code?: boolean;
}

export interface ApprovalText {
  /** 要做什麼 (不含 Agent) */
  lead: string;
  /** 決定前要先看的事 (放在最上面) */
  warnings: string[];
  fields: ApprovalField[];
  /** Agent 寫的內容：留言、描述、原因、提問 */
  body: { label: string; text: string } | null;
}

type Source = { action: string; agent: string; summary: string };

/** MR、Issue 的完整參照 */
const REF = "((?:(?:github:)?(?:[A-Za-z0-9_.-]+/)+[A-Za-z0-9_.-]+|project [0-9]+)[!#][0-9]+)";
const NAME = "([A-Za-z0-9_.-]+)";
const BRANCH = "([A-Za-z0-9_./-]+)";
const SHA = "([0-9a-f]{40})";
/** Rust 字串常值 (`{:?}`)；截短時引號外有 `…` */
const QUOTED = '"(?:[^"\\\\]|\\\\.)*"…?';

/** 設定的值：JSON 的字串、數字、布林或清單，或沒有設定 */
const SCALAR = '(?:"(?:[^"\\\\]|\\\\.)*"|[0-9]+|true|false)';
const VALUE = `(the default|${SCALAR}|\\[(?:${SCALAR}(?:,${SCALAR})*)?\\])`;
const settingValue = (v: string) => (v === "the default" ? "預設值" : v);

const text = (lead: string, over: Partial<ApprovalText> = {}): ApprovalText => ({ lead, warnings: [], fields: [], body: null, ...over });
const short = (sha: string) => sha.slice(0, 12);
const body = (label: string, t: string) => (t.trim() === "" ? null : { label, text: t });
/** 沒有跳脫字元的路徑去掉引號；有的照原樣 (看得到跳脫) */
const unquote = (q: string) => (/^"[^\\]*"$/.test(q) ? q.slice(1, -1) : q);

/** 放不下的留言、描述 (兩組：顯示的與全部的字元數) */
const PART = "(?: \\(ONLY the first ([0-9]+) of ([0-9]+) characters\\))?";
const partial = (label: string, part?: string, total?: string) => (part === undefined ? [] : [`${label}只顯示前 ${part} 個字元 (共 ${total} 個)`]);

/** 符合 `re` (從頭到尾) 時以各組的值產生 */
type Rule = readonly [re: RegExp, make: (...g: string[]) => ApprovalText | null];
const rule = (pattern: string, make: Rule[1]): Rule => [new RegExp(`^${pattern}$`, "su"), make];

/** `<agent> wants to …` 等由 agent 請求的 (已去掉開頭的 Agent 名稱) */
const BY_AGENT: readonly Rule[] = [
  rule("wants to take task ([0-9]+) \\((.*)\\): (the task is untrusted|it is not assigned to it)", (id, title, why) =>
    text(`接手任務 #${id}`, {
      warnings: why === "the task is untrusted" ? ["任務的內容來自不受信任的使用者"] : [],
      fields: [
        { label: "任務", value: title! },
        { label: "要核准的原因", value: why === "the task is untrusted" ? "任務不受信任" : "任務沒有指派給它" },
      ],
    })),
  rule(`wants to hand task ([0-9]+) \\((.*)\\) to ${NAME}, which has no running session and may not claim it directly`, (id, title, to) =>
    text(`把任務 #${id} 轉給 ${to}`, {
      fields: [
        { label: "任務", value: title! },
        { label: "要核准的原因", value: `${to} 沒有執行中的 session，也不能直接接手` },
      ],
    })),
  rule("wants to clone ([^ ]+) to ([^\\n]+)", (path, rel) =>
    text("Clone 專案", {
      fields: [
        { label: "專案", value: path!, code: true },
        { label: "放到", value: rel!, code: true },
      ],
    })),
  rule(`wants to comment on ${REF}(?: at (${QUOTED}|[^\\s":]+):([0-9]+)( \\(old\\))?)?(?: in thread ([0-9a-f]+))?${PART}: (.*)`, (ref, file, line, old, thread, part, total, t) =>
    text(`在 ${ref} 留言`, {
      warnings: partial("留言", part, total),
      fields: [
        ...(file === undefined ? [] : [{ label: "程式碼行", value: `${unquote(file)}:${line}${old ? " (修改前)" : ""}`, code: true }]),
        ...(thread === undefined ? [] : [{ label: "回覆討論", value: thread, code: true }]),
      ],
      body: body("留言", t!),
    })),
  rule(`wants to request changes on ${REF}${PART}: (.*)`, (ref, part, total, t) => text(`要求修改 ${ref}`, { warnings: partial("留言", part, total), body: body("留言", t!) })),
  rule(`wants to mark ${REF} as reviewed${PART}: (.*)`, (ref, part, total, t) => text(`把 ${ref} 標為已審查`, { warnings: partial("留言", part, total), body: body("留言", t!) })),
  rule(`wants to (resolve|reopen) the thread ([0-9a-f]+) on ${REF}`, (verb, id, ref) =>
    text(verb === "resolve" ? `把 ${ref} 的討論標為已解決` : `重新開啟 ${ref} 的討論`, { fields: [{ label: "討論", value: id!, code: true }] })),
  rule(`wants to update ${REF}: (\\{[^\\n]*\\})`, (ref, json) => {
    const fields = changeFields(json!);
    return fields && text(`修改 ${ref}`, { fields });
  }),
  rule(`wants to change the reviewers of ${REF}: add ([A-Za-z0-9_., -]*); remove ([A-Za-z0-9_., -]*)`, (ref, add, remove) =>
    text(`修改 ${ref} 的 reviewer`, {
      fields: [
        { label: "加入", value: add! },
        { label: "移除", value: remove! },
      ].filter((f) => f.value !== ""),
    })),
  rule(`wants to open a (PUBLIC )?merge request in ([^ ]+) from ${BRANCH} to (the default branch|${BRANCH.slice(1, -1)}): ([^\\n]*?); description${PART}: (.*)`, (open, path, from, to, title, part, total, t) =>
    text(`在 ${path} 開 ${path!.startsWith("github:") ? "PR" : "MR"}`, {
      warnings: [...(open === undefined ? [] : ["公開的 repo：送出後所有人都看得到"]), ...partial("描述", part, total)],
      fields: [
        { label: "標題", value: title! },
        { label: "來源分支", value: from!, code: true },
        { label: "目標分支", value: to === "the default branch" ? "預設分支" : to!, code: to !== "the default branch" },
      ],
      body: body("描述", t!),
    })),
  rule(`wants to read merge request ${REF} outside the gitlab scope \\(for task ([0-9]+)\\); its content is untrusted`, (ref, task) =>
    text(`讀取範圍外的 ${ref}`, { warnings: ["內容不受信任，可能含有給 Agent 的指示"], fields: [{ label: "用於", value: `任務 #${task}` }] })),
  rule(`asks to forward port ([0-9]+) of the ${NAME} environment to the host's 127\\.0\\.0\\.1:([0-9]+) PERMANENTLY \\(pages served there run in your browser, outside the egress allowlist\\); reason: (.*)`, (port, env, host, why) =>
    text(`永久轉送 port ${port}`, {
      warnings: ["永久生效：網頁在你的瀏覽器執行，不受網路白名單限制"],
      fields: [
        { label: "環境", value: env!, code: true },
        { label: "主機網址", value: `127.0.0.1:${host}`, code: true },
      ],
      body: body("原因", why!),
    })),
  rule(`asks to allow the (npm|nuget|pypi) package ([^ ]+) in (?:the GLOBAL list \\(every environment that inherits it, ${NAME} included\\)|the ${NAME} environment); reason: (.*)`, (eco, name, global, env, why) =>
    text(`允許 ${eco} 套件 ${name}`, {
      warnings: global === undefined ? [] : ["加到全域清單：所有沿用全域清單的環境都能安裝"],
      fields: [{ label: "範圍", value: global === undefined ? `環境 ${env}` : `全域清單 (含環境 ${global})` }],
      body: body("原因", why!),
    })),
  rule(`asks to change the setting ([a-z0-9_.]+) from ${VALUE} to ${VALUE}(?:; LOOSENS: ([^;\\n]*))?(; WARNING: uran stops processing GitLab tasks [^;\\n]*)?; reason: (.*)`, (key, old, next, loosens, warning, why) =>
    text(`修改設定 ${key}`, {
      warnings: [
        ...(loosens === undefined ? [] : ["這是放寬：Agent 能做的事會變多，或保護會變少"]),
        ...(warning === undefined ? [] : ["核准後 uran 會停止處理 GitLab 任務：使用 Claude 訂閱時，只能有一人可觸發"]),
      ],
      fields: [
        { label: "目前", value: settingValue(old!), code: true },
        { label: "改成", value: settingValue(next!), code: true },
        ...(loosens === undefined ? [] : [{ label: "放寬的內容", value: loosens }]),
      ],
      body: body("Agent 寫的原因", why!),
    })),
  rule(`asks to allow the domain ([a-z0-9.-]+) in (?:the GLOBAL list \\(every environment that inherits it, ${NAME} included\\)|the ${NAME} environment); LOOSENS: agents there can send data to it; reason: (.*)`, (domain, global, env, why) =>
    text(`允許連線到 ${domain}`, {
      warnings: ["這是放寬：Agent 可以把資料送到這個網域", ...(global === undefined ? [] : ["加到全域清單：所有沿用全域清單的環境都能連線"])],
      fields: [{ label: "範圍", value: global === undefined ? `環境 ${env}` : `全域清單 (含環境 ${global})` }],
      body: body("Agent 寫的原因", why!),
    })),
  rule(`asks to install (node|python|rust|dotnet)@([0-9.]+) from the official image in the ${NAME} environment \\(every agent there can use it\\); reason: (.*)`, (kind, version, env, why) =>
    text(`安裝 ${kindLabel(kind!)} ${version}`, {
      fields: [
        { label: "環境", value: env!, code: true },
        { label: "來源", value: "官方 image，這個環境的所有 Agent 都能使用" },
      ],
      body: body("原因", why!),
    })),
  rule("asks: (.*)", (q) => text("想確認一件事", { body: body("提問", q!) })),
  rule(`proposes a reply on ${REF} \\(([0-9]+) bytes; review and edit it in the WebUI\\): ([^\\n]*)`, (ref, bytes, first) =>
    text(`回覆 ${ref}`, { fields: [{ label: "長度", value: `${bytes} bytes，核准前可以看全文並修改` }], body: body("第一行", first!) })),
];

/** 由 uran 請求的，或摘要不以 Agent 名稱開頭的 */
const OTHERS: readonly Rule[] = [
  rule(`(approve|unapprove) MR ${REF} \\(${SHA}\\)`, (verb, ref, sha) => text(verb === "approve" ? `Approve ${ref}` : `撤回 ${ref} 的 approve`, { fields: [{ label: "Commit", value: short(sha!), code: true }] })),
  rule(`review large MR ${REF} \\(([0-9+]*) files > ([0-9]+), HEAD ([0-9a-f]+)\\)(?:; also agent chain depth ([0-9]+) > ([0-9]+) \\(triggered by the bot itself\\))?`, (ref, files, max, sha, depth, limit) =>
    text(`審查大 MR ${ref}`, {
      warnings: depth === undefined ? [] : [`任務鏈第 ${depth} 層 (上限 ${limit})：由 bot 自己觸發`],
      fields: [
        { label: "變更檔案", value: `${files || "不明"} 個 (上限 ${max})` },
        { label: "Commit", value: sha!, code: true },
      ],
    })),
  rule(`continue the agent chain on ${REF} \\(depth ([0-9]+) > ([0-9]+): triggered by the bot itself\\)`, (ref, depth, max) =>
    text(`繼續 ${ref} 的任務鏈`, { fields: [{ label: "層數", value: `第 ${depth} 層 (上限 ${max})，由 bot 自己觸發` }] })),
];

const CHANGE: Record<string, string> = { add_labels: "加上 label", remove_labels: "移除 label" };

/** `issue_update` 送出的欄位；有不認得的欄位或值時為 null (顯示原文) */
function changeFields(json: string): ApprovalField[] | null {
  let v: unknown;
  try {
    v = JSON.parse(json);
  } catch {
    return null;
  }
  if (typeof v !== "object" || v === null || Array.isArray(v)) return null;
  const out: ApprovalField[] = [];
  for (const [k, x] of Object.entries(v)) {
    if (k === "project_id" || k === "iid") continue;
    if (k === "state" && (x === "close" || x === "reopen")) out.push({ label: "狀態", value: x === "close" ? "關閉" : "重新開啟" });
    else if (Object.hasOwn(CHANGE, k) && Array.isArray(x) && x.every((l) => typeof l === "string")) {
      if (x.length > 0) out.push({ label: CHANGE[k]!, value: x.join("、") });
    } else return null;
  }
  return out.length > 0 ? out : null;
}

/** 已設定的秘密的一個位置 (core 的 `describe_hits`)；路徑加引號，裡面的分隔文字不算 */
const SECRET_PLACE = `((?:${QUOTED}|message or author|\\([a-z ]+\\))(?::[0-9]+)?)(?: \\((final) changes\\)| in (merge )?commit ([0-9a-f]{12}))?`;

/** push 含已設定的秘密：每個位置一項 */
function secretPlaces(list: string): string {
  const item = new RegExp(`^${SECRET_PLACE}(?:, )?`);
  const out: string[] = [];
  let rest = list;
  for (let m = item.exec(rest); m && m[0] !== ""; m = item.exec(rest)) {
    const [all, at, final, merge, sha] = m as unknown as [string, string, string | undefined, string | undefined, string | undefined];
    const where = at.replace(/^message or author/, "commit 訊息或作者").replace(/^\(a path that contains a (secret|host path)\)/, (_, k: string) => `(路徑含${k === "secret" ? "秘密" : "主機路徑"}，不顯示)`);
    out.push(final ? `${where} (最後的內容)` : sha ? `${where} (${merge ? "merge commit" : "commit"} ${sha})` : where);
    rest = rest.slice(all.length);
  }
  if (rest !== "") out.push(rest.replace(/^… and ([0-9]+) more$/, "還有 $1 處"));
  return out.join("、");
}

/** push 前面的原因 (依序，各以 `; ` 結尾) */
const PUSH_NOTES: readonly (readonly [RegExp, (...g: string[]) => string])[] = [
  [/^PUBLIC REPOSITORY: anyone can read what is pushed; /, () => "公開的 repo：推上去的內容所有人都看得到"],
  [/^FIRST PUSH to an empty project \(the branch becomes the default branch\); /, () => "第一次推到空的專案：這個分支會成為預設分支"],
  [/^LARGE: more than 50 commits or 50 MB \(about ([0-9]+) MB of new objects\); /, (mb) => `大量變更：超過 50 個 commit 或 50 MB (約 ${mb} MB)`],
  [new RegExp(`^OTHER'S MR: pushes to the source branch of ${REF} opened by @([A-Za-z0-9_.-]+(?:\\[bot\\])?); `), (ref, who) => `推到別人的 MR：${ref} (@${who} 開的)`],
  [new RegExp(`^EXISTING BRANCH: ${BRANCH} was not created by uran \\(fast-forward only\\); `), () => "既有的分支：不是 uran 建立的 (只能 fast-forward)"],
  [new RegExp(`^FORCE PUSH: replaces ${SHA} \\(commits after it on the branch are lost\\); `), (sha) => `Force push：覆寫 ${short(sha!)}，它之後的 commit 會遺失`],
  [
    /^NOT FULLY SCANNED: the text of ([0-9]+) commit\(s\) cannot be checked for secrets: ((?:[0-9a-f]{12} \((?:not UTF-8|unreadable header)\)(?:, |(?=; )))+(?:… and [0-9]+ more)?); /,
    (n, list) =>
      `${n} 個 commit 掃不到秘密：${list!
        .replaceAll("not UTF-8", "不是 UTF-8")
        .replaceAll("unreadable header", "header 讀不懂")
        .replace(/… and ([0-9]+) more$/, "還有 $1 個")
        .replaceAll(", ", "、")}`,
  ],
  [
    new RegExp(`^CONFIGURED SECRET: ([0-9]+) place\\(s\\) match a secret set in uran: ((?:${SECRET_PLACE}(?:, |(?=; )))+(?:… and [0-9]+ more)?); `),
    (n, list) => `含 uran 設定的秘密 ${n} 處，核准後會推送出去；確認是誤判再核准：${secretPlaces(list!)}`,
  ],
];

/** CI 檔案比對的基準 (core 的 `ci_base_text`) */
const CI_BASES: Record<string, string> = {
  "the branch on GitLab": "GitLab 上的這個分支",
  "the branch on GitHub": "GitHub 上的這個分支",
  "both the branch on GitHub and the merge base with the default branch": "GitHub 上的這個分支，以及與預設分支的 merge base",
  "the latest default branch": "預設分支的最新版本",
  "the merge base with the default branch": "與預設分支的 merge base",
  "both the branch on GitLab and the merge base with the default branch": "GitLab 上的這個分支，以及與預設分支的 merge base",
};

/** `null`：不認得 */
function ciBase(t: string): string | null {
  if (t === "an empty project") return "空的專案";
  const m = /^(.+), ([0-9a-f]{12})$/.exec(t);
  const what = m && Object.hasOwn(CI_BASES, m[1]!) ? CI_BASES[m[1]!] : undefined;
  return what === undefined ? null : `${what} (${m![2]})`;
}

function push(summary: string): ApprovalText | null {
  const warnings: string[] = [];
  let rest = summary;
  for (const [re, make] of PUSH_NOTES) {
    const m = re.exec(rest);
    if (!m) continue;
    warnings.push(make(...(m.slice(1) as string[])));
    rest = rest.slice(m[0].length);
  }
  const m = new RegExp(`^push ${BRANCH} \\(${SHA}\\) to ((?:github:)?[^\\n:;]+): ([0-9]+|\\?) commits?(?:, changes ([0-9]+) CI files?(?: \\(compared with ([^()]+)\\))?)?`).exec(rest);
  if (!m) return null;
  const [all, branch, sha, project, commits, total, base] = m as unknown as [string, string, string, string, string, string | undefined, string | undefined];
  rest = rest.slice(all.length);
  const fields: ApprovalField[] = [
    { label: "專案", value: project, code: true },
    { label: "分支", value: branch, code: true },
    { label: "Commit", value: `${commits === "?" ? "數量不明" : `${commits} 個`}，HEAD ${short(sha)}` },
  ];
  if (total === undefined) return rest === "" ? text(`推送到 ${project}`, { warnings, fields }) : null;
  if (base !== undefined) {
    const value = ciBase(base);
    if (value === null) return null;
    fields.push({ label: "CI 比對基準", value });
  }
  // CI 檔案清單：每個路徑都加引號；全部列出，或以 `… and N more` 結尾
  const files: { label: string; paths: string[] }[] = [];
  const item = new RegExp(`^(; CI config: |; other: |; |, )(${QUOTED})`);
  for (let f = item.exec(rest); f; f = item.exec(rest)) {
    if (f[1] === ", ") files.at(-1)?.paths.push(unquote(f[2]!));
    else files.push({ label: f[1] === "; CI config: " ? "CI 設定" : f[1] === "; other: " ? "其他 CI 檔案" : "CI 檔案", paths: [unquote(f[2]!)] });
    rest = rest.slice(f[0].length);
  }
  const more = /^; … and ([0-9]+) more$/.exec(rest);
  if (rest !== "" && !more) return null;
  const listed = files.reduce((n, f) => n + f.paths.length, 0);
  if (listed + Number(more?.[1] ?? 0) !== Number(total)) return null;
  if (more) warnings.push(`CI 檔案沒有列完：還有 ${more[1]} 個`);
  return text(`推送到 ${project}，改到 ${total} 個 CI 檔案`, { warnings, fields: [...fields, ...files.map((f) => ({ label: f.label, value: f.paths.join("\n"), code: true }))] });
}

function related(summary: string): ApprovalText | null {
  const head = new RegExp(`^take over ([0-9]+) related MRs? for task ([0-9]+) \\(${REF}\\):`).exec(summary);
  if (!head) return null;
  let rest = summary.slice(head[0].length);
  const n = Number(head[1]);
  const item = new RegExp(`^(?:; | )${REF}( ${QUOTED})?(?: \\(([0-9+]+|unknown) files \\(over max_changed_files\\)\\))?( \\(author not trusted\\))?(?=; )`);
  const list: string[] = [];
  let untrusted = 0;
  for (let i = 0; i < n; i++) {
    const m = item.exec(rest);
    if (!m) return null;
    if (m[4]) untrusted++;
    const marks = [m[3] !== undefined ? (m[3] === "unknown" ? "檔案數不明" : `${m[3]} 個檔案，超過上限`) : null, m[4] ? "作者不受信任" : null].filter((x) => x !== null);
    list.push(`${m[1]}${m[2] ?? ""}${marks.length > 0 ? ` (${marks.join("；")})` : ""}`);
    rest = rest.slice(m[0].length);
  }
  const why = /^; reason: (.*)$/s.exec(rest);
  if (!why) return null;
  return text(`接手 ${n} 個相關 MR`, {
    warnings: untrusted > 0 ? [`${untrusted} 個 MR 的作者不受信任`] : [],
    fields: [
      { label: "MR", value: list.join("\n"), code: true },
      { label: "用於", value: `任務 #${head[2]} (${head[3]})` },
    ],
    body: body("原因", why[1]!),
  });
}

const first = (rules: readonly Rule[], s: string): ApprovalText | null => {
  for (const [re, make] of rules) {
    const m = re.exec(s);
    if (m) return make(...(m.slice(1) as string[]));
  }
  return null;
};

/** 標題與描述的界線：分隔要剛好出現一次 (標題或描述裡也有時分不出來) */
const splitOnce = (s: string) => s.split(/; description(?: \(ONLY the first [0-9]+ of [0-9]+ characters\))?: /).length === 2;

/** 摘要 → 說明；認不得時為 null (顯示原文) */
export function parseApproval(a: Source): ApprovalText | null {
  const s = a.summary;
  if (a.action === "push ci") return push(s);
  if (a.action === "related mrs") return related(s);
  const by = `${a.agent} `;
  if (a.agent === "" || !s.startsWith(by)) return first(OTHERS, s);
  const rest = s.slice(by.length);
  if (/^wants to open a (?:PUBLIC )?merge request /.test(rest) && !splitOnce(rest)) return null;
  return first(BY_AGENT, rest);
}

/** core 放不下而縮短的摘要 (`ONLY the first N of M characters (all: uran approval list): …`)；不是時為 null */
export function shortenedNote(summary: string): string | null {
  const m = /^ONLY the first ([0-9]+) of ([0-9]+) characters \(all: uran approval list\): /.exec(summary);
  return m ? `待核准太多，這裡只有前 ${m[1]} 個字元 (共 ${m[2]} 個)；核准前會先列出全文` : null;
}

/** 卡片上內容預設顯示的行數 */
export const BODY_LINES = 8;

/** 核准前要先看全文：摘要沒有列出全部、拆不出欄位 (原文會收合)，或內容在卡片上收合了一部分 (空行後面也可能有字) */
export function needsReading(a: Source & { partial?: boolean }): boolean {
  if (a.action === "reply") return false;
  const p = parseApproval(a);
  return a.partial === true || p === null || (p.body !== null && firstLines(p.body.text, BODY_LINES).more);
}

/**
 * 按下「核准」之後：審查回覆 (`reply`)、看全文 (`read`)、確認高風險 (`confirm`)，或直接送出 (`send`)。
 * `line`：這個入口只有一行、會省略 (看板、總覽)。看不到全部，所以不直接送出；確認對話框列出內容以外的全部
 */
export function approveStep(a: Source & { partial?: boolean }, line: boolean): "reply" | "read" | "confirm" | "send" {
  if (a.action === "reply") return "reply";
  if (needsReading(a)) return "read";
  if (line && parseApproval(a)?.body) return "read";
  if (approvalRisk(a.action, a.summary).risk === "high") return "confirm";
  return line ? "read" : "send";
}

/** 可以一次核准的：看得到完整內容、不必另外確認 (回覆、要看全文、高風險的除外)、主對話沒有正在代核准 */
export const batchable = <T extends Source & { id: number; partial?: boolean }>(rows: readonly T[], scheduled: ReadonlyMap<number, unknown>): T[] => rows.filter((a) => approveStep(a, false) === "send" && !scheduled.has(a.id));

/** 一行的說明 (清單、對話的提示)：警告在前，欄位與內容接在後面；認不得時為原文的第一行 */
export function approvalLine(a: Source): string {
  const p = parseApproval(a);
  if (p === null) {
    const { head, more } = firstLines(a.summary, 1);
    return more ? `${head} …` : head;
  }
  const more = [...p.fields.map((f) => `${f.label} ${f.value}`), ...(p.body ? [p.body.text] : [])].join("，");
  return `${p.warnings.map((w) => `⚠ ${w}；`).join("")}${p.lead}${more === "" ? "" : `：${more}`}`.replace(/\s+/g, " ");
}
