// 核准摘要 (core 的 approval_text.rs) → 畫面上的說明、警告、欄位與內容。
// 摘要裡有 agent 寫的文字，所以只認從頭到尾符合固定格式的；分隔不只出現一次、看不出界線，或格式不認得時回傳 null，畫面顯示原文。
// 樣本 tests/fixtures/approvals.json 由 core 的測試產生，格式改變時兩邊的測試都會失敗。

import { approvalRisk, firstLines } from "./approvals";
import { heldText, PLACE_END, scanPlaces } from "./scan";
import { toolLabel } from "./coreText";
import { kindLabel } from "./envComponents";
import { pipelineText } from "./gitlab";
import { changeLines, items, loosenText } from "./flowChange";

export interface ApprovalField {
  label: string;
  value: string;
  /** 路徑、分支等以等寬字顯示 */
  code?: boolean;
  /** 值本身看得出是什麼：待核准的卡片不顯示名稱 (螢幕閱讀器仍會讀) */
  bare?: boolean;
  /** 不是 uran 寫的 (Agent 寫的標題、GitLab 上的標題)：待核准的卡片加底色 */
  written?: boolean;
}

export interface ApprovalText {
  /** 要做什麼 (不含 Agent) */
  lead: string;
  /** `lead` 結尾的套件 (名稱連到官方網站的套件頁) */
  pkg?: { eco: string; name: string };
  /** 決定前要先看的事 (放在最上面) */
  warnings: string[];
  /** 補充說明 (卡片的 ⓘ)；會影響決定的放在 warnings */
  help?: string;
  fields: ApprovalField[];
  /** 新增流程的步驟 (`next`：直接接到下一個) */
  steps?: FlowStep[];
  /** 看到同樣做法的對話 */
  chats?: { id: string; title: string }[];
  /** Agent 寫的內容：留言、描述、原因、提問 */
  body: { label: string; text: string } | null;
}

export interface FlowStep {
  name: string;
  /** 誰做；由你做時為 null */
  who: string | null;
  next: boolean;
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

/** 放寬了什麼 (core 的 `loosening_what`)；沒列到的附原文 */
const LOOSENS: Record<string, string> = {
  "moves the directory the agent can write": "核准後 Agent 可以寫入的資料夾會換位置",
  "adds packages to the agent image (their install scripts run as root at build time)": "核准後會在 agent image 加裝套件，建置時以 root 執行它們的安裝程式",
  "loads the C# language server, which runs MSBuild and the targets of every C# project it opens (repo code)": "核准後會啟用 C# language server，它會執行所開啟專案裡的 MSBuild 程式碼",
  "shortens the npm cooldown (newly published, possibly malicious versions get installed sooner)": "核准後會更快裝到剛發佈的 npm 版本，其中可能有惡意程式",
  "opens the WebUI (an admin page for this system) on localhost": "核准後會在 localhost 開啟 WebUI，它可以管理整個 uran",
  "sends Claude Code usage data to Anthropic": "核准後會把 Claude Code 的使用資料傳給 Anthropic",
  "applies later settings, including looser ones, without anyone running `uran start`": "核准後設定會自動套用，包含放寬的，不用有人執行 uran start",
  "removes decoy files, so an agent that searches for credentials is less likely to be noticed": "核准後誘餌檔會變少，Agent 亂找憑證時較不容易發現",
  "audits tools and prompts from a hook instead of OpenTelemetry (denials are recorded only with the next prompt)": "核准後稽核改由 hook 記錄，被拒絕的操作要到下一個 prompt 才會記下",
  "keeps WebUI logins valid or unattended chat turns running for longer": "核准後 WebUI 的登入或沒人看的對話回合會維持更久",
  "allows more force pushes or discarding of git changes": "核准後 Agent 更容易 force push 或捨棄 git 的修改",
  "makes the bot's comments visible to everyone who can see the merge request or issue (not only project members)": "核准後看得到 MR 或 Issue 的人都看得到 bot 的留言，不限專案成員",
  "widens what the GitLab connector may read or post": "核准後 bot 在 GitLab 能讀取或發出的內容會變多",
  "gives the stored `github` token (if any) back to the agents, whose pushes with it are not scanned or approved": "核准後 Agent 會拿到你存的 GitHub token (有設定的話)，用它 push 不會掃描，也不會問你",
  "lets agents push and open pull requests in public GitHub repositories without asking (everyone can see them at once)": "核准後 Agent 推送或開 PR 到公開的 repo 都不會再問你，所有人馬上看得到",
  "widens what the GitHub connector may read or write": "核准後 Agent 在 GitHub 能讀取或寫入的內容會變多",
  "turns on a feature that starts agent turns by itself (flows, schedules or the lobby)": "核准後會開啟流程、排程或大廳，Agent 的回合之後會自己開始",
  "lets the claude.ai account operate the agent from other devices (Remote Control)": "核准後可以用 claude.ai 帳號從其他裝置操作 Agent",
  "reports less about dependencies, or sends more package names to registries and deps.dev": "核准後套件檢查提醒得比較少，或會把更多套件名稱送去查詢",
  "allows agents to do more than before": "核准後 Agent 能做的事會變多",
};
const loosensText = (v: string) => (Object.hasOwn(LOOSENS, v) ? LOOSENS[v]! : `核准後會放寬限制：${v}`);

const text = (lead: string, over: Partial<ApprovalText> = {}): ApprovalText => ({ lead, warnings: [], fields: [], body: null, ...over });
const short = (sha: string) => sha.slice(0, 12);
const body = (label: string, t: string) => (t.trim() === "" ? null : { label, text: t });
/** 沒有跳脫字元的路徑去掉引號；有的照原樣 (看得到跳脫) */
const unquote = (q: string) => (/^"[^\\]*"$/.test(q) ? q.slice(1, -1) : q);

/** 放不下的留言、描述 (兩組：顯示的與全部的字元數) */
const PART = "(?: \\(ONLY the first ([0-9]+) of ([0-9]+) characters\\))?";
const partial = (label: string, part?: string, total?: string) => (part === undefined ? [] : [`${label}太長，這裡只有前 ${part} 個字 (共 ${total} 個)`]);

/** 流程放寬的一項：引號外沒有 `;` */
const LOOSE_ITEM = '(?!reason: )(?:[^";\\n]|"(?:[^"\\\\]|\\\\.)*")+';

/** 摘要結尾根據的對話 (core 的 `approval_text::seen`)；步驟的文字以 `> ` 開頭，不會混進來 */
const SEEN = new RegExp(`\\nseen in chat ([0-9a-f-]{36}) (${QUOTED})$`, "u");
function splitSeen(s: string): { changes: string; chats: { id: string; title: string }[] } {
  const chats: { id: string; title: string }[] = [];
  for (let m = SEEN.exec(s); m !== null; m = SEEN.exec(s)) {
    chats.unshift({ id: m[1]!, title: unquote(m[2]!) });
    s = s.slice(0, m.index);
  }
  return { changes: s, chats };
}

/** 新增流程的步驟，依 core 列出的順序 */
function flowSteps(changes: string): FlowStep[] {
  const lines = changes.split("\n");
  const added = lines.map((l) => new RegExp(`^added step (${QUOTED}) by (.*?):?$`, "u").exec(l)).filter((m) => m !== null);
  return added.map((m, i) => ({
    name: unquote(m[1]!),
    who: m[2] === "you" ? null : m[2]!.split(", ").join("、"),
    next: lines.some((l) => l.startsWith(`connected ${m[1]} → ${added[i + 1]?.[1]}`)),
  }));
}

/** 符合 `re` (從頭到尾) 時以各組的值產生 */
type Rule = readonly [re: RegExp, make: (...g: string[]) => ApprovalText | null];
const rule = (pattern: string, make: Rule[1]): Rule => [new RegExp(`^${pattern}$`, "su"), make];

/** `<agent> wants to …` 等由 agent 請求的 (已去掉開頭的 Agent 名稱) */
const BY_AGENT: readonly Rule[] = [
  rule("wants to take task ([0-9]+) \\((.*)\\): (the task is untrusted|it is not assigned to it)", (id, title, why) =>
    text(`接手任務 #${id}`, {
      warnings: why === "the task is untrusted" ? ["任務內容是不受信任的人寫的，請先看過"] : [],
      fields: [
        { label: "任務", value: title!, written: true },
        { label: "為什麼問你", value: why === "the task is untrusted" ? "任務不受信任" : "任務沒有指派給它" },
      ],
    })),
  rule(`wants to hand task ([0-9]+) \\((.*)\\) to ${NAME}, which has no running session and may not claim it directly`, (id, title, to) =>
    text(`把任務 #${id} 轉給 ${to}`, {
      fields: [
        { label: "任務", value: title!, written: true },
        { label: "為什麼問你", value: `${to} 沒有執行中的 session，也不能直接接手` },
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
    text(thread === undefined ? `在 ${ref} 留言` : `回覆 ${ref} 的討論串`, {
      warnings: partial("留言", part, total),
      fields: [
        ...(file === undefined ? [] : [{ label: "程式碼行", value: `${unquote(file)}:${line}${old ? " (修改前)" : ""}`, code: true, bare: true }]),
        ...(thread === undefined ? [] : [{ label: "討論串", value: thread, code: true }]),
      ],
      body: body("留言", t!),
    })),
  rule(`wants to send text matching your scan rules with ([a-z_]+) \\((rule .*?${PLACE_END})\\)${PART}: (.*)`, (op, places, part, total, t) => {
    const at = scanPlaces(places!);
    return at === null
      ? null
      : text(`${toolLabel(op!) ?? op}，內容符合掃描規則`, { warnings: partial("內容", part, total), fields: at.map((p) => ({ label: p.rule, value: p.at })), body: body("內容", t!) });
  }),
  rule(`wants to use ([a-z_]+) after reading possible instructions \\(((?:in its main chat, )?it read (?:content with \\S+|text that looks like instructions \\(rule .*?${PLACE_END}\\)))\\)${PART}: (.*)`, (op, why, part, total, t) =>
    text(`${toolLabel(op!) ?? op}，這段對話${heldText(why!)}`, { warnings: partial("內容", part, total), body: body("內容", t!) })),
  rule(`wants to request changes on ${REF}${PART}: (.*)`, (ref, part, total, t) => text(`要求修改 ${ref}`, { warnings: partial("留言", part, total), body: body("留言", t!) })),
  rule(`wants to mark ${REF} as reviewed${PART}: (.*)`, (ref, part, total, t) => text(`把 ${ref} 標為已審查`, { warnings: partial("留言", part, total), body: body("留言", t!) })),
  rule(`wants to (resolve|reopen) the thread ([0-9a-f]+) on ${REF}`, (verb, id, ref) =>
    text(verb === "resolve" ? `把 ${ref} 的討論標為已解決` : `重新開啟 ${ref} 的討論`, { fields: [{ label: "討論", value: id!, code: true }] })),
  rule(`wants to update ${REF}: (\\{[^\\n]*\\})`, (ref, json) => {
    const fields = changeFields(json!);
    return fields && text(`修改 ${ref}`, { fields });
  }),
  rule(`wants to (?:rerun the failed jobs of pipeline ([0-9]+)|start a new pipeline) for ${REF} at commit ([0-9a-f]{12}); author ([A-Za-z0-9_.-]+)`, (id, ref, sha, author) =>
    text(id === undefined ? `為 ${ref} 觸發新的 pipeline` : `重跑 ${ref} 失敗的 job`, {
      fields: [
        ...(id === undefined ? [] : [{ label: "Pipeline", value: `#${id}`, code: true }]),
        { label: "Commit", value: sha!, code: true },
        { label: "MR 作者", value: author === "unknown" ? "不明" : author! },
      ],
    })),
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
        { label: "標題", value: title!, written: true },
        { label: "分支", value: `${from} → ${to === "the default branch" ? "預設分支" : to}`, code: true, bare: true },
      ],
      body: body("描述", t!),
    })),
  rule(`wants to read merge request ${REF} outside the gitlab scope \\(for task ([0-9]+)\\); its content is untrusted`, (ref, task) =>
    text(`讀取範圍外的 ${ref}`, { warnings: ["內容不受信任，可能藏有給 Agent 的指示"], fields: [{ label: "用於", value: `任務 #${task}` }] })),
  rule(`asks to forward port ([0-9]+) of the ${NAME} environment to the host's (127\\.0\\.0\\.1:[0-9]+|https://[a-z0-9-]+\\.localhost:[0-9]+) PERMANENTLY \\(pages served there run in your browser, outside the egress allowlist\\); reason: (.*)`, (port, env, at, why) =>
    text(`永久轉送 port ${port}`, {
      warnings: ["沒有期限：開啟的網頁在你的瀏覽器執行，不受網路白名單限制"],
      fields: [
        { label: "環境", value: env!, code: true },
        // 寫出 http 或 https：看得出有沒有用 HTTPS
        { label: "網址", value: at!.startsWith("https://") ? at! : `http://${at!}`, code: true },
      ],
      body: body("原因", why!),
    })),
  rule("proposes a lesson for all its later sessions(?: \\(they grow to ([0-9]+) characters\\))?: ([^\\n]*)\\nreason: ([^\\n]*)", (size, lesson, why) =>
    text("以後都照這條檢討做", {
      warnings: size === undefined ? [] : [`自我檢討會增加到 ${size} 個字，每個 session 都會讀：建議先整理`],
      fields: [{ label: "檢討", value: lesson!, written: true }],
      body: body("原因", why!),
    })),
  rule("wants to move ([0-9]+) of its ([0-9]+) lessons into its CLAUDE\\.md(?:; REMOVES or rewrites ([0-9]+) of its lines)?\\nnote: ([^\\n]*)", (n, total, gone, note) =>
    text(`把 ${n} 則檢討整理到 CLAUDE.md`, {
      warnings: gone === undefined ? [] : [`會刪掉或改寫 CLAUDE.md 原有的 ${gone} 行`],
      fields: n === total ? [] : [{ label: "留下", value: `${Number(total) - Number(n)} 則檢討` }],
      body: body("說明", note!),
    })),
  rule(`asks to allow the (npm|nuget|pypi) package ([^ ]+) in (?:the GLOBAL list \\(every environment that inherits it, ${NAME} included\\)|the ${NAME} environment); reason: (.*)`, (eco, name, global, env, why) =>
    text(`允許 ${eco} 套件 ${name}`, {
      pkg: { eco: eco!, name: name! },
      ...(global === undefined ? { fields: [{ label: "環境", value: env! }] } : { help: `會加到全域清單，沿用它的環境都能安裝，包含 ${global}。` }),
      body: body("原因", why!),
    })),
  rule("asks to turn on package learn mode for ([0-9]+) minutes; LOOSENS: every agent in every environment can install ANY package, malicious ones included; reason: (.*)", (minutes, why) =>
    text(`開啟套件學習模式 ${minutes} 分鐘`, {
      warnings: ["核准後到結束前，所有 Agent 都能安裝任何套件，包含惡意的"],
      body: body("原因", why!),
    })),
  rule(`asks to change the setting ([a-z0-9_.]+) from ${VALUE} to ${VALUE}(?:; LOOSENS: ([^;\\n]*))?(; WARNING: uran stops processing GitLab tasks [^;\\n]*)?; reason: (.*)`, (key, old, next, loosens, warning, why) =>
    text(`修改設定 ${key}`, {
      warnings: [
        ...(loosens === undefined ? [] : [loosensText(loosens)]),
        ...(warning === undefined ? [] : ["核准後 uran 會停止處理 GitLab 任務，因為用 Claude 訂閱時只能有一個人觸發"]),
      ],
      fields: [
        { label: "目前", value: settingValue(old!), code: true },
        { label: "改成", value: settingValue(next!), code: true },
      ],
      body: body("原因", why!),
    })),
  rule(`asks to allow the domain ([a-z0-9.-]+) in (?:the GLOBAL list \\(every environment that inherits it, ${NAME} included\\)|the ${NAME} environment); LOOSENS: agents there can send data to it; reason: (.*)`, (domain, global, env, why) =>
    text(`允許連線到 ${domain}`, {
      warnings: ["核准後 Agent 可以把資料送到這個網域"],
      ...(global === undefined ? { fields: [{ label: "環境", value: env! }] } : { help: `會加到全域清單，沿用它的環境都能連線，包含 ${global}。` }),
      body: body("原因", why!),
    })),
  rule(`asks to install (node|python|rust|dotnet|playwright)@([0-9.]+) from the official image in the ${NAME} environment \\(every agent there can use it\\); reason: (.*)`, (kind, version, env, why) =>
    text(`安裝 ${kindLabel(kind!)} ${version}`, {
      help: "這個環境的所有 Agent 都能用。",
      fields: [{ label: "環境", value: env! }],
      body: body("原因", why!),
    })),
  rule(`asks to start the flow (${QUOTED}) \\(([0-9]+) steps by ([^)\\n]*)\\); reason: ([^\\n]*)\\n(.*)`, (name, steps, agents, why, task) =>
    text(`執行流程「${unquote(name!)}」`, {
      fields: [
        { label: "Agent", value: agents!.split(", ").join("、") },
        { label: "步驟", value: `${steps} 步` },
        { label: "原因", value: why!, written: true },
      ],
      body: body("任務", task!),
    })),
  rule(`asks to (change the flow|change run ([0-9]+) of the flow|add the flow) (${QUOTED}); LOOSENS: (${LOOSE_ITEM}(?:; ${LOOSE_ITEM})*); reason: ([^\\n]*)\\n(.*)`, (verb, run, name, loosens, why, rest) => {
    const { changes, chats } = splitSeen(rest!);
    const title = `流程「${unquote(name!)}」`;
    return text(run !== undefined ? `改這一次執行的${title}` : verb === "add the flow" ? `新增${title}` : `改${title}`, {
      // 新增的標題已經寫了；回顧提出的由「根據」表示
      warnings: items(loosens!)
        .filter((l) => l !== "adds a flow" && l !== "comes from a look back at your chats")
        .map(loosenText),
      fields: [{ label: "原因", value: why!, written: true }],
      ...(verb === "add the flow" ? { steps: flowSteps(changes) } : {}),
      ...(chats.length > 0 ? { chats } : {}),
      body: body("改了什麼", changeLines(changes)),
    });
  }),
  rule(`wants to merge ${REF} from (\\S+) into (\\S+) \\(${SHA}\\); pipeline: ([a-z_]+); unresolved threads: ([0-9]+\\+?); approvals: ([0-9]+) \\(([0-9]+) more required\\); squash: (yes|no); delete source branch: (yes|no); title: (.*)`, (ref, from, into, sha, pipeline, open, approved, left, squash, remove, title) =>
    text(`合併 ${ref}`, {
      warnings: [
        ...(pipeline === "success" ? [] : [pipeline === "none" ? "這個 commit 沒有跑 pipeline" : `Pipeline：${pipelineText(pipeline!)}`]),
        ...(open === "0" ? [] : [`還有 ${open} 個未解決的討論`]),
        ...(left === "0" ? [] : [`還需要 ${left} 個核准`]),
      ],
      fields: [
        { label: "標題", value: title!, written: true },
        { label: "分支", value: `${from} → ${into}`, code: true },
        { label: "Commit", value: short(sha!), code: true },
        { label: "Pipeline", value: pipeline === "none" ? "沒有" : pipelineText(pipeline!) },
        { label: "未解決的討論", value: open! },
        { label: "核准數", value: left === "0" ? approved! : `${approved} (還需要 ${left})` },
        { label: "合併方式", value: [squash === "yes" ? "Squash" : "保留 commit", remove === "yes" ? "刪除來源分支" : "保留來源分支"].join("、") },
      ],
    })),
  rule("asks: (.*)", (q) => text("想確認一件事", { body: body("提問", q!) })),
  rule(`proposes a reply on ${REF} \\(([0-9]+) bytes; review and edit it in the WebUI\\): ([^\\n]*)`, (ref, bytes, first) =>
    text(`回覆 ${ref}`, { help: `回覆全文共 ${bytes} bytes。`, body: body("第一行", first!) })),
];

/** 由 uran 請求的，或摘要不以 Agent 名稱開頭的 */
const OTHERS: readonly Rule[] = [
  rule(`(approve|unapprove) MR ${REF} \\(${SHA}\\)`, (verb, ref, sha) => text(verb === "approve" ? `Approve ${ref}` : `撤回 ${ref} 的 approve`, { fields: [{ label: "Commit", value: short(sha!), code: true }] })),
  rule(`review large MR ${REF} \\(([0-9+]*) files > ([0-9]+), HEAD ([0-9a-f]+)\\)(?:; also agent chain depth ([0-9]+) > ([0-9]+) \\(triggered by the bot itself\\))?`, (ref, files, max, sha, depth, limit) =>
    text(`審查大 MR ${ref}`, {
      warnings: depth === undefined ? [] : [`Bot 自己觸發的任務到了第 ${depth} 層 (上限 ${limit})`],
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
      if (x.length > 0) out.push({ label: CHANGE[k]!, value: x.join("、"), written: true });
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
  [/^FIRST PUSH to an empty project \(the branch becomes the default branch\); /, () => "空專案的第一次推送：這個分支會變成預設分支"],
  [/^LARGE: more than 50 commits or 50 MB \(about ([0-9]+) MB of new objects\); /, (mb) => `推送很大：超過 50 個 commit 或 50 MB (約 ${mb} MB)`],
  [new RegExp(`^OTHER'S MR: pushes to the source branch of ${REF} opened by @(${NAME.slice(1, -1)}(?:\\[bot\\])?); `), (ref, who) => `會推到別人的 MR：${ref} (@${who} 開的)`],
  [new RegExp(`^EXISTING BRANCH: ${BRANCH} was not created by uran \\(fast-forward only\\); `), () => "這個分支不是 uran 建立的，只會加 commit，不會覆寫"],
  [new RegExp(`^FORCE PUSH: replaces ${SHA} \\(commits after it on the branch are lost\\); `), (sha) => `會覆寫 ${short(sha!)}，它之後的 commit 會不見`],
  [
    /^NOT FULLY SCANNED: the text of ([0-9]+) commit\(s\) cannot be checked for secrets: ((?:[0-9a-f]{12} \((?:not UTF-8|unreadable header)\)(?:, |(?=; )))+(?:… and [0-9]+ more)?); /,
    (n, list) =>
      `${n} 個 commit 無法檢查秘密：${list!
        .replaceAll("not UTF-8", "不是 UTF-8")
        .replaceAll("unreadable header", "header 讀不懂")
        .replace(/… and ([0-9]+) more$/, "還有 $1 個")
        .replaceAll(", ", "、")}`,
  ],
  [
    new RegExp(`^CONFIGURED SECRET: ([0-9]+) place\\(s\\) match a secret set in uran: ((?:${SECRET_PLACE}(?:, |(?=; )))+(?:… and [0-9]+ more)?); `),
    (n, list) => `有 ${n} 處和 uran 設定的秘密相同，核准後會推送出去，確定是誤判才核准：${secretPlaces(list!)}`,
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

/** 自動靜態掃描的類別 (`uran-sinks`；core 的 static_scan.rs) */
const SCAN_CATEGORIES: Record<string, string> = {
  exfil: "把環境變數送到外部",
  supply: "安裝或建置時執行的外部內容",
  secret: "寫死的秘密",
  hidden: "看不見的字元",
  prompt: "寫給 AI 的指示",
  agent: "AI 的設定檔有異動",
  eval: "動態執行程式碼",
  process: "執行外部程式",
  http: "HTTP 請求",
  net: "網路連線",
  file: "讀寫檔案",
  deserialize: "反序列化",
  sql: "組合 SQL",
  xss: "輸出 HTML",
  redirect: "重新導向",
  xml: "解析 XML",
  ldap: "LDAP 查詢",
  regex: "動態的 regex",
  proto: "改寫物件屬性",
  crypto: "較弱的加密或亂數",
  config: "放寬安全設定",
  memory: "unsafe 程式碼",
  entropy: "疑似隨機金鑰的字串",
};
const CATEGORY = `(?:${Object.keys(SCAN_CATEGORIES).join("|")})`;
const SCAN_COUNTS = `(nothing found|${CATEGORY} [0-9]+(?:, ${CATEGORY} [0-9]+)*)(?:, ([0-9]+) in tests)?(?:, ([0-9]+) file\\(s\\) not scanned)?(?:, ([0-9]+) file\\(s\\) skipped)?`;
/** 截短的路徑在引號外接 `...`：`…` 留給「沒列完要核准的內容」 */
const SCAN_PATH = '"(?:[^"\\\\]|\\\\.)*"(?:\\.\\.\\.)?';
const SCAN_PLACE = `(${SCAN_PATH}):([0-9]+) \\((${CATEGORY})\\)`;
const SCAN = new RegExp(`^STATIC SCAN: (?:not scanned \\((${QUOTED})\\)|${SCAN_COUNTS}(?:: ((?:${SCAN_PATH}:[0-9]+ \\(${CATEGORY}\\)(?:, |(?=; )))+)(?:\\.\\.\\. and ([0-9]+) more)?)?); `);

/** 自動靜態掃描的結果：只是提醒；只有 `exfil` 另外列為警告 */
function scanFields(m: RegExpExecArray): ApprovalField[] {
  const [, error, counts, tests, unscanned, skipped, places, more] = m;
  const label = "自動掃描";
  if (error !== undefined) return [{ label, value: `沒有掃描 (${unquote(error)})` }];
  const found = counts === "nothing found" ? ["沒有要注意的地方"] : counts!.split(", ").map((c) => c.replace(/^([a-z]+) ([0-9]+)$/, (_, cat: string, n: string) => `${SCAN_CATEGORIES[cat]} ${n} 處`));
  if (tests !== undefined) found.push(`測試程式 ${tests} 處`);
  if (unscanned !== undefined) found.push(`${unscanned} 個檔案沒有掃描`);
  if (skipped !== undefined) found.push(`略過 ${skipped} 個官方函式庫或 Office 檔`);
  const list = [...(places ?? "").matchAll(new RegExp(SCAN_PLACE, "g"))].map(([, path, line, cat]) => `${unquote(path!)}:${line} (${SCAN_CATEGORIES[cat!]})`);
  if (more !== undefined) list.push(`還有 ${more} 處`);
  return [{ label, value: found.join("、") }, ...(list.length > 0 ? [{ label: "掃描到的位置", value: list.join("\n"), code: true }] : [])];
}

/** 套件檢查 (core 的 sca.rs) 的說明 → 畫面上的文字；依序比對 */
const SEVERITY: Record<string, string> = { critical: "嚴重", high: "高", medium: "中", low: "低", unknown: "不明" };
const PACKAGE_FLAGS: readonly (readonly [RegExp, (...g: string[]) => string])[] = [
  [/^malware (.+)$/, (id) => `惡意套件 ${id}`],
  [/^([0-9]+) vulnerabilit(?:y|ies) known \/ worst (critical|high|medium|low|unknown)$/, (n, worst) => `${n} 個已知漏洞 (最高：${SEVERITY[worst!]})`],
  [/^downloads from (.+)$/, (url) => `從 ${url} 下載`],
  [/^hash changed for the same version$/, () => "同一版的 hash 變了"],
  [/^hash differs from the registry$/, () => "hash 與 registry 上的不同"],
  [/^not in the registry$/, () => "registry 上找不到"],
  [/^license was (.+)$/, (l) => `原本的授權是 ${l}`],
  [/^license (.*)$/, (l) => `授權 ${l}`],
  [/^unknown license$/, () => "查不到授權"],
  [/^unrecognized license (.+)$/, (l) => `不認得的授權 ${l}`],
  [/^published ([0-9]+) days? ago$/, (n) => (n === "0" ? "不到 1 天前發佈" : `${n} 天前發佈`)],
  [/^runs a script when installed$/, () => "安裝時會執行腳本"],
  [/^not fully checked$/, () => "沒有查完"],
  [/^not looked up online: is private$/, () => "私有套件，沒有上網查授權等資料"],
  [/^not looked up online: may be private$/, () => "可能是私有套件，沒有上網查授權等資料"],
  [/^needed by (.+)$/, (via) => `由 ${via} 帶入`],
  [/^development only$/, () => "只在開發時用"],
  [/^no fixed version: (.+?)(?: and ([0-9]+) more)?$/, (names, n) => `沒寫固定版本，沒有檢查：${names}${n === undefined ? "" : ` 等，還有 ${n} 個`}`],
  [/^does not match package\.json: (.+)$/, (names) => `與 package.json 不一致：${names}`],
];
/** core 已換掉值裡面的引號與括號，所以可以直接依它們分段 */
const PLAIN = '"([^"\\\\]*)"';
const PACKAGE_ITEM = '"[^"\\\\]*" \\([^()]*\\)';
const PACKAGES = new RegExp(
  `^PACKAGES: (NEEDS APPROVAL: )?(?:not checked \\(${PLAIN}\\)|([0-9]+) changed, ([0-9]+) to check(?:, ([0-9]+) already vulnerable before)?(?:, ([0-9]+) not looked up)?(?:, licenses ${PLAIN})?((?:, incomplete "[^"\\\\]*")*)(?:: (${PACKAGE_ITEM}(?:, ${PACKAGE_ITEM})*)(?:, \\.\\.\\. and ([0-9]+) more)?)?); `,
);

function packageFlag(flag: string): string {
  for (const [re, make] of PACKAGE_FLAGS) {
    const m = re.exec(flag);
    if (m) return make(...(m.slice(1) as string[]));
  }
  return flag;
}

/** 沒有檢查到的部分；不認得的 (例如檔案讀不懂的原因) 顯示原文 */
const packageGap = (gap: string) =>
  gap
    .replace(/^vulnerability data is ([0-9]+) days old$/, "漏洞資料是 $1 天前的")
    .replace(/^could not look up ([0-9]+) packages?$/, "$1 個套件沒有查完")
    .replace(/^([0-9]+) packages are not listed$/, "套件太多，$1 個沒有列出來")
    .replace(/^([0-9]+) more problems$/, "還有 $1 項沒檢查到")
    .replace(/^([0-9]+) problems$/, "$1 項")
    .replace(/a symlink, submodule or unreadable path, not read$/, "是 symlink、submodule 或讀不懂的路徑，沒有讀")
    .replace(/^vulnerabilities: (.+)$/, "漏洞：$1");

/** 套件檢查的結果：惡意套件、AGPL 與 GPL、沒有檢查成功列為警告，其他只是提醒 */
function packageParts(m: RegExpExecArray): { warnings: string[]; fields: ApprovalField[] } {
  const [, ask, error, changed, count, before, skipped, licenses, gaps, items, more] = m;
  const label = "套件檢查";
  if (error !== undefined) return { warnings: ["沒有檢查套件，不知道有沒有問題"], fields: [{ label, value: `沒有檢查 (${error})` }] };
  const list = [...(items ?? "").matchAll(/"([^"\\]*)" \(([^()]*)\)/g)].map(([, what, flags]) => ({ what: what!.replace(/ from ([^ ]+)$/, " (原本是 $1)"), flags: flags!.split(", ") }));
  const having = (re: RegExp) => list.filter((i) => i.flags.some((f) => re.test(f))).length;
  const warnings: string[] = [];
  if (having(/^malware /) > 0) warnings.push("有已知的惡意套件");
  if (having(/^license (?!was )/) > 0) warnings.push("有 AGPL 或 GPL 授權的套件，用在產品裡可能要公開原始碼");
  else if (ask !== undefined) warnings.push("有套件的授權要你核准，或沒有查到授權");
  const total = [`改了 ${changed} 個`, count === "0" ? "沒有要注意的" : `${count} 個要注意`];
  if (before !== undefined) total.push(`${before} 個原本就有漏洞`);
  if (skipped !== undefined) total.push(`${skipped} 個可能是私有套件，只比對漏洞，沒有上網查授權等資料`);
  const fields: ApprovalField[] = [{ label, value: total.join("、") }];
  const missing = [...(gaps ?? "").matchAll(/, incomplete "([^"\\]*)"/g)].map((g) => packageGap(g[1]!));
  if (missing.length > 0) fields.push({ label: "沒檢查到的", value: missing.join("\n") });
  if (list.length > 0) {
    const rows = list.map((i) => `${i.what}：${i.flags.map(packageFlag).join("、")}`);
    if (more !== undefined) rows.push(`還有 ${more} 個`);
    fields.push({ label: "要注意的套件", value: rows.join("\n") });
  }
  if (licenses !== undefined) fields.push({ label: "授權", value: licenses.split(" / ").map((l) => l.replace(/^unknown ([0-9]+)$/, "查不到 $1").replace(/^([0-9]+) more$/, "其他 $1 種")).join("、") });
  return { warnings, fields };
}

function push(summary: string): ApprovalText | null {
  const warnings: string[] = [];
  let rest = summary;
  let verb = "Push ";
  for (const [re, make] of PUSH_NOTES) {
    const m = re.exec(rest);
    if (!m) continue;
    if (m[0].startsWith("FORCE PUSH: ")) verb = "Force push ";
    warnings.push(make(...(m.slice(1) as string[])));
    rest = rest.slice(m[0].length);
  }
  const packages = PACKAGES.exec(rest);
  if (packages) rest = rest.slice(packages[0].length);
  const deps = packages ? packageParts(packages) : { warnings: [], fields: [] };
  warnings.push(...deps.warnings);
  const scan = SCAN.exec(rest);
  if (scan) rest = rest.slice(scan[0].length);
  const scanOnly = scan ? scanFields(scan) : [];
  if (scan?.[2] && /(?:^|, )exfil [0-9]/.test(scan[2])) warnings.push("有程式讀環境變數並送到外部，可能外洩 token");
  const scanned = [...deps.fields, ...scanOnly];
  const help = scanOnly.length > 1 ? { help: "自動掃描只列出要多看一眼的地方，不一定有問題。" } : {};
  const m = new RegExp(`^push ${BRANCH} \\(${SHA}\\) to ((?:github:)?[^\\n:;]+): ([0-9]+|\\?) commits?(?:, changes ([0-9]+) CI files?(?: \\(compared with ([^()]+)\\))?)?`).exec(rest);
  if (!m) return null;
  const [all, branch, sha, project, commits, total, base] = m as unknown as [string, string, string, string, string, string | undefined, string | undefined];
  rest = rest.slice(all.length);
  const fields: ApprovalField[] = [
    { label: "分支", value: branch, code: true, bare: true },
    { label: "Commit", value: `${commits === "?" ? "commit 數量不明" : `${commits} 個 commit`} (${short(sha)})`, bare: true },
  ];
  if (total === undefined) return rest === "" ? text(`${verb}到 ${project}`, { warnings, ...help, fields: [...fields, ...scanned] }) : null;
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
  if (more) warnings.push(`還有 ${more[1]} 個 CI 檔案沒列出來`);
  return text(`${verb}到 ${project}，改到 ${total} 個 CI 檔案`, { warnings, ...help, fields: [...fields, ...files.map((f) => ({ label: f.label, value: f.paths.join("\n"), code: true, bare: f.paths.length === 1 })), ...scanned] });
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
      { label: "MR", value: list.join("\n"), code: true, written: true },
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
  return m ? `待核准的太多，這裡只有前 ${m[1]} 個字 (共 ${m[2]} 個)` : null;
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
export const batchable = <T extends Source & { id: number; partial?: boolean }>(rows: readonly T[], scheduled: (a: T) => boolean): T[] => rows.filter((a) => approveStep(a, false) === "send" && !scheduled(a));

/** 一行的說明 (清單、對話的提示)：警告在前，欄位、補充說明與內容接在後面；認不得時為原文的第一行 */
export function approvalLine(a: Source): string {
  const p = parseApproval(a);
  if (p === null) {
    const { head, more } = firstLines(a.summary, 1);
    return more ? `${head} …` : head;
  }
  const more = [...p.fields.map((f) => `${f.label} ${f.value}`), ...(p.help === undefined ? [] : [p.help.replace(/。$/, "")]), ...(p.body ? [p.body.text] : [])].join("，");
  return `${p.warnings.map((w) => `⚠ ${w}；`).join("")}${p.lead}${more === "" ? "" : `：${more}`}`.replace(/\s+/g, " ");
}
