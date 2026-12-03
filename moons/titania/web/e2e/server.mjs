// 只為前端測試的假伺服器：伺服器端的行為 (請求檢查、session、退避等) 以 moons/titania/src 與
// moons/titania/tests 為準，這裡只模仿前端需要的部分，不可當成規格或拿來驗證伺服器。
// E2E 用的小伺服器 (只用 Node 內建模組)：提供 dist、送出與 docs/web.md 相同的 CSP 與安全 header，
// 每次回應頁面產生新的 nonce 並注入 <script>/<link rel="stylesheet"> (含 SRI)，/api/* 以假資料回應。
// 只監聽 localhost，僅供測試。
// 另在 PORT+1 起一個「localhost 的其他伺服器」(例如 agent 寫的 dev server)，記錄收到的 Cookie：
// cookie 不分 port，瀏覽器會把 WebUI 的 cookie 也送給它；測試確認只拿到 cookie 時無法使用 API。

import { createHash, randomBytes, timingSafeEqual } from "node:crypto";
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { extname, join, normalize, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const PORT = Number(process.argv[2] ?? 4781);
const OTHER_PORT = PORT + 1;
const ORIGIN = `http://localhost:${PORT}`;
const DIST = resolve(fileURLToPath(new URL("../dist", import.meta.url)));
const USER = "uran";
const PASSWORD = "correct horse battery";
const COOKIE = "uran-e2e"; // 測試走 http，不能用 __Host- (需要 Secure)
/** 與 titania 相同：閒置 30 分鐘失效 (背景輪詢不延長) */
const IDLE_MS = 30 * 60_000;
/** 測試用的時鐘偏移：/__e2e/advance?ms= 讓伺服器的時間往前走 */
let clockOffset = 0;
const clock = () => Date.now() + clockOffset;

const TYPES = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml",
};

function csp(nonce) {
  return [
    "default-src 'none'",
    `script-src 'nonce-${nonce}' 'strict-dynamic'`,
    `style-src 'nonce-${nonce}'`,
    "img-src 'self' data:",
    "font-src 'self'",
    "connect-src 'self'",
    "manifest-src 'self'",
    "form-action 'self'",
    "frame-ancestors 'none'",
    "base-uri 'none'",
    "object-src 'none'",
    "worker-src 'none'",
    "require-trusted-types-for 'script'",
    "trusted-types 'none'",
    "report-to csp",
  ].join("; ");
}

function securityHeaders(nonce) {
  return {
    "Content-Security-Policy": csp(nonce),
    "Reporting-Endpoints": 'csp="/api/csp-report"',
    "Cross-Origin-Opener-Policy": "same-origin",
    "Cross-Origin-Embedder-Policy": "require-corp",
    "Cross-Origin-Resource-Policy": "same-origin",
    "Origin-Agent-Cluster": "?1",
    "X-Content-Type-Options": "nosniff",
    "X-Frame-Options": "DENY",
    "Referrer-Policy": "no-referrer",
    "Permissions-Policy": "camera=(), microphone=(), geolocation=(), usb=(), payment=(), clipboard-read=(), clipboard-write=(self)",
    "Cache-Control": "no-store",
    "X-DNS-Prefetch-Control": "off",
  };
}

// ---- 假資料 ----

const now = Date.now();
const iso = (offsetMin) => new Date(now + offsetMin * 60_000).toISOString();
export const XSS_TITLE = "<img src=x onerror=alert(1)> ‮gnp.exe​尾";

const CONFIG_DEFAULTS = {
  engine: "auto",
  workspace: "/home/uran/uran-workspace",
  "agent.memory": "8g",
  "agent.cpus": "4",
  "agent.git_user_name": "Claude Agent",
  "agent.git_user_email": "claude-agent@localhost",
  "agent.image_max_age_days": 7,
  "agent.apt_packages": [],
  "agent.npm_min_age_days": 3,
  "agent.telemetry": false,
  "gitlab.enabled": true,
  "gitlab.url": "https://gitlab.example.com",
  "gitlab.trusted_users": ["alice", "bob"],
  "gitlab.bot_username": "uran-bot",
  "gitlab.branch_prefix": "uran/",
  "gitlab.poll_interval": 60,
  "gitlab.comment_visibility": "internal",
  "gitlab.projects": ["group/app"],
  "gitlab.groups": [],
  "gitlab.allow.review_mr": true,
  "gitlab.allow.process_issue": true,
  "gitlab.allow.comment": true,
  "gitlab.allow.issue_update": false,
  "gitlab.allow.clone": true,
  "gitlab.allow.push": true,
  "gitlab.allow.create_mr": true,
  "gitlab.allow.approve": false,
  "gitlab.allow.mr_update": false,
  "gitlab.mr.label": "agent::review",
  "gitlab.mr.allow_untrusted_creators": false,
  "gitlab.mr.max_changed_files": 200,
  "gitlab.mr.large_mr": "ask",
  "gitlab.mr.max_related": 5,
  "gitlab.mr.trusted_users": null,
  "gitlab.issue.label": "agent::todo",
  "gitlab.issue.allow_untrusted_creators": false,
  "gitlab.issue.trusted_users": null,
  "gitlab.approval.push_ci": "ask",
  "gitlab.approval.approve": "ask",
  "gitlab.repo_claude.keep": ["claude_md"],
  "gitlab.state_labels": true,
  "auto.duration_minutes": 30,
  "auto.max_agents": 2,
  "auto.task_minutes": 15,
  "auto.daily_limit": 20,
  "db.enabled": false,
  "web.enabled": true,
  "web.port": 1781,
  "web.user": "uran",
};
const READ_ONLY = new Set(["web.enabled", "web.port", "web.user", "agent.apt_packages"]);
const CONFIRM = new Set(["workspace", "gitlab.url"]);
const WEB_SECRETS = ["anthropic-api-key", "claude-oauth-token", "github", "gitlab-bot-token"];

const state = {
  sessions: new Map(), // sid -> { csrf, last }
  requests: [], // { method, path, poll } (測試確認哪些請求是背景輪詢)
  cspReports: [],
  tasks: [
    { id: 12, title: "MR !34 review: 修正登入流程", body: "第一行\n第二行", status: "claimed", source: "gitlab", agent: "main", untrusted: false, created: iso(-90), updated: iso(-5) },
    { id: 16, title: XSS_TITLE, body: "<script>alert(1)</script>\n‮evil", status: "queued", source: "gitlab", agent: null, untrusted: true, created: iso(-120), updated: iso(-120) },
    { id: 18, title: "整理 roadmap", body: "", status: "queued", source: "user", agent: null, untrusted: false, created: iso(-300), updated: iso(-300) },
    { id: 9, title: "已完成的任務", body: "", status: "done", source: "user", agent: "auto-1", untrusted: false, created: iso(-900), updated: iso(-600) },
  ],
  approvals: [
    { id: 3, action: "改 CI 的 push", agent: "main", task_id: 12, summary: ".gitlab-ci.yml @@ -12,6 +12,9 @@\n+  - cargo clippy\n- allow_failure: true", status: "pending", created: iso(-10), expires: iso(23 * 60 + 30) },
    { id: 2, action: "approve MR", agent: "reviewer", task_id: 15, summary: "MR !40", status: "approved", created: iso(-200), expires: iso(1000) },
  ],
  network: [
    { domain: "api.anthropic.com", include_subdomains: false },
    { domain: ".static.crates.io", include_subdomains: true },
    // 舊版允許、現在加入時會被拒絕的網域：仍要能移除
    { domain: "host.docker.internal", include_subdomains: false },
  ],
  // 共 71 筆 (每頁 50 筆：2 頁)；npm 56 筆 (2 頁)、pypi 9 筆、nuget 6 筆
  packages: [
    { ecosystem: "npm", name: "left-pad" },
    { ecosystem: "pypi", name: "requests" },
    ...Array.from({ length: 55 }, (_, i) => ({ ecosystem: "npm", name: `pkg-${String(i + 1).padStart(2, "0")}` })),
    ...Array.from({ length: 8 }, (_, i) => ({ ecosystem: "pypi", name: `pylib${i + 1}` })),
    ...Array.from({ length: 6 }, (_, i) => ({ ecosystem: "nuget", name: `Contoso.Lib${i + 1}` })),
  ],
  secrets: [
    { name: "anthropic-api-key", set: false, updated: null },
    { name: "claude-oauth-token", set: true, updated: iso(-60 * 24 * 3) },
    { name: "github", set: false, updated: null },
    { name: "gitlab-bot-token", set: true, updated: iso(-60 * 24) },
    { name: "web-password", set: true, updated: iso(-60) },
    { name: "db-password", set: true, updated: iso(-60) },
  ],
  /** 設定值 (與 core 的級別表相同：唯讀與待確認的鍵另列) */
  config: new Map(Object.entries(CONFIG_DEFAULTS)),
  /** 有提案的鍵 */
  pending: new Set(["workspace"]),
  /** 收到的 Secret 寫入 (只記名稱) */
  secretWrites: [],
  nextTask: 100,
  // 測試用：API 的回應延遲 ("METHOD path" -> ms)，確認載入中與送出中的畫面
  delays: new Map(),
  auto: { until: null, started: 3, ready: true },
  learn: { state: "review", started: now - 30 * 60_000, until: now - 10 * 60_000 },
  learned: [
    { ecosystem: "npm", name: "loose-envify" },
    { ecosystem: "pypi", name: "requests-oauthlib" },
  ],
  learnApplied: [],
};

const GiB = 1024 ** 3;
const MiB = 1024 ** 2;

function system() {
  const c = (name, cpu, used, limit, extra = {}) => ({
    name,
    state: "running",
    cpu_x10: cpu,
    mem_used: used,
    mem_limit: limit,
    swap_used: null,
    swap_total: null,
    net_rx: 12 * MiB,
    net_tx: 3 * MiB,
    pids: 7,
    ports: "",
    ...extra,
  });
  return {
    containers: [
      c("agent", 1835, 6.9 * GiB, 8 * GiB, { swap_used: 512 * MiB, swap_total: 2 * GiB, pids: 42 }),
      c("audit", 4, 40 * MiB, 7.6 * GiB),
      c("egress", 12, 30 * MiB, 7.6 * GiB, { ports: "3128/tcp" }),
      c("miranda", 2, 8 * MiB, 7.6 * GiB),
      c("oberon", 9, 22 * MiB, 7.6 * GiB),
      c("portia", 31, 7.3 * GiB, 7.6 * GiB),
      c("telemetry", 6, 45 * MiB, 7.6 * GiB),
      c("titania", 3, 12 * MiB, 7.6 * GiB),
    ],
    cpus: 4,
    mem_total: 16 * GiB,
    swap_total: 2 * GiB,
    swap_used: 512 * MiB,
  };
}

function usage() {
  return {
    agents: [
      {
        name: "main",
        cpu_x10: 1520,
        mem: 2.4 * GiB,
        background: 2,
        procs: [
          { pid: 412, command: "node /usr/lib/node_modules/@anthropic-ai/claude-code/cli.js", cpu_x10: 820, mem: 1.1 * GiB, seconds: 5400 },
          { pid: 980, command: "npm run dev -- --port 5173 --token [secret]", cpu_x10: 600, mem: 900 * MiB, seconds: 1200 },
          { pid: 1011, command: `sh -c ${XSS_TITLE}`, cpu_x10: 100, mem: 4 * MiB, seconds: 30 },
        ],
      },
      { name: "auto-1", cpu_x10: 315, mem: 1.2 * GiB, background: 0, procs: [{ pid: 2001, command: "claude -p", cpu_x10: 315, mem: 1.2 * GiB, seconds: 300 }] },
    ],
  };
}

function autoView() {
  const active = state.auto.until !== null && state.auto.until > Date.now();
  return {
    active,
    until_ms: active ? state.auto.until : null,
    started_24h: state.auto.started,
    daily_limit: 20,
    max_agents: 2,
    task_minutes: 15,
    duration_minutes: 30,
    ready: state.auto.ready,
    runs: [{ agent: "auto-1", task_id: 16, remaining_s: 432 }],
  };
}

const records = (kind) =>
  Array.from({ length: 45 }, (_, i) => {
    const ts = iso(-i * 11);
    // 網站：i = 3 為 port 造成的封鎖 (加白名單也沒用)；i = 6 與 i = 0 同網域 (允許後兩列都顯示「已允許」)
    if (kind === "hosts") {
      const host = i === 3 ? "blocked3.example.com:22" : i === 6 ? "blocked0.example.com:443" : `blocked${i}.example.com:443`;
      return { ts, agent: "172.19.0.5", name: i % 3 === 0 ? host : "api.anthropic.com:443", group: "CONNECT", detail: String(1200 + i), outcome: i % 3 === 0 ? "blocked" : "allowed" };
    }
    // 套件：i = 8 為白名單以外的拒絕原因 (沒有允許)
    if (kind === "packages")
      return { ts, agent: "", name: i % 4 === 0 ? `left-pad-${i}` : "react", group: i % 5 === 0 ? "pypi" : "npm", detail: "download 1.3.0", outcome: i === 8 ? "deny:unattributed-request" : i % 4 === 0 ? "deny:not-allowlisted" : "allow" };
    if (kind === "rejected") return { ts, agent: i % 2 ? "main" : "auto-1", name: "Bash", group: "", detail: "printenv", outcome: "config" };
    return { ts, agent: i % 2 ? "main" : "auto-1", name: i % 3 ? "Bash" : "Read", group: "", detail: i === 0 ? XSS_TITLE : `git status --short ${i}`, outcome: i % 7 === 0 ? "failed" : "ok" };
  });

// 登入、查看的紀錄只在對應的類別出現 (預設的變更與登入仍是 250 筆，與其他測試一致)
const hostAudit = (category) => [
  ...(category === "logins" || category === "views"
    ? [
  { ts: iso(-1), event: "web_login", summary: "actor=uran source=uran via=web" },
  { ts: iso(-1.5), event: "web_logout", summary: "actor=uran count=2 reason=others source=uran via=web" },
  { ts: iso(-1.8), event: "web_login_failed", summary: "failures=1 source=uran user=mallory via=web" },
  { ts: iso(-2), event: "web_view", summary: "actor=uran path=/api/tasks query=status=open source=uran via=web" },
      ]
    : []),
  ...auditEntries("host"),
];

const INITIAL = structuredClone({ network: state.network, packages: state.packages, learn: state.learn, auto: state.auto });

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Agent 的 todo 與交接 (文字是 agent 寫的：core 已把隱藏字元換成 �，前端只以純文字顯示)
const agentTodos = () => ({
  todos: [
    { agent: "main", todo_id: 3, text: "更新 CHANGELOG", status: "open", task_id: null, updated: iso(-30) },
    { agent: "main", todo_id: 4, text: "補上登入流程的整合測試", status: "doing", task_id: 12, updated: iso(-5) },
    { agent: "main", todo_id: 7, text: "<img src=x onerror=alert(1)> �gnp.exe�尾", status: "open", task_id: null, updated: iso(-3) },
    { agent: "reviewer", todo_id: 9, text: "看完 MR !34 的 review 意見", status: "open", task_id: 16, updated: iso(-60) },
  ],
  handovers: [{ handover_id: 2, task_id: 12, from: "main", to: "reviewer", reason: "main 在等核准，我可以先處理測試", created: iso(-8) }],
});

const agents = () => [
  { name: "main", state: "waiting", task_id: 12, task_title: state.tasks.find((t) => t.id === 12)?.title ?? null },
  { name: "auto-1", state: "working", task_id: 16, task_title: XSS_TITLE },
  { name: "reviewer", state: "idle", task_id: null, task_title: null },
];

// 250 筆：每頁 20 筆時 13 頁 (頁碼按鈕會省略)、50 筆時 5 頁、100 筆時 3 頁
const auditEntries = (source) =>
  Array.from({ length: 250 }, (_, i) => ({
    ts: iso(-i * 7),
    event: source === "host" ? (i % 3 === 0 ? "settings_changed" : "task_added") : "task_claimed",
    summary: i === 0 ? `via=web user=uran note=${XSS_TITLE}` : `via=cli seq=${i}`,
  }));

function overview() {
  const open = state.tasks.filter((t) => t.status === "queued" || t.status === "claimed");
  return {
    status: {
      services: ["egress", "portia", "miranda", "oberon", "prospero", "titania"].map((name) => ({ name, state: "running" })).concat([{ name: "db", state: "missing" }]),
      tasks: {
        queued: open.filter((t) => t.status === "queued").length,
        claimed: open.filter((t) => t.status === "claimed").length,
        done_today: 6,
        failed_today: 1,
      },
      approvals_pending: state.approvals.filter((a) => a.status === "pending").length,
    },
    approvals: state.approvals.filter((a) => a.status === "pending"),
    agents: agents(),
    events: auditEntries("host").slice(0, 6),
  };
}

// ---- HTTP ----

function send(res, status, body, extra = {}) {
  const data = body === undefined ? "" : JSON.stringify(body);
  res.writeHead(status, { ...securityHeaders(randomBytes(16).toString("base64")), "Content-Type": "application/json", ...extra });
  res.end(data);
}

/** 有效 (未閒置逾時) 的 session id；逾時的刪除 */
function cookieSid(req) {
  const m = /(?:^|;\s*)uran-e2e=([0-9a-f]{64})(?:;|$)/.exec(req.headers.cookie ?? "");
  const s = m && state.sessions.get(m[1]);
  if (!s) return null;
  if (clock() - s.last >= IDLE_MS) {
    state.sessions.delete(m[1]);
    return null;
  }
  return m[1];
}

/** 與 titania 相同：X-Uran-Poll 沒有時 false，正好一個 `1` 時 true，其他 (重複、其他值) 為 null (400) */
function pollHeader(req) {
  const v = req.headersDistinct["x-uran-poll"];
  if (v === undefined) return false;
  return v.length === 1 && v[0] === "1" ? true : null;
}

/** 與 titania 相同：header 正好一個，且與 session 的 token 位元組完全相等 (常數時間比較) */
function tokenOk(req, csrf) {
  const v = req.headersDistinct["x-uran-csrf"];
  if (!v || v.length !== 1) return false;
  const a = Buffer.from(v[0]);
  const b = Buffer.from(csrf);
  return a.length === b.length && timingSafeEqual(a, b);
}

async function readBody(req, limit = 70_000) {
  const chunks = [];
  let size = 0;
  for await (const c of req) {
    size += c.length;
    if (size > limit) throw Object.assign(new Error("too large"), { status: 413 });
    chunks.push(c);
  }
  const text = Buffer.concat(chunks).toString("utf8");
  try {
    return JSON.parse(text);
  } catch {
    throw Object.assign(new Error("invalid json"), { status: 400 });
  }
}

async function serveIndex(res) {
  const nonce = randomBytes(16).toString("base64");
  let html = await readFile(join(DIST, "index.html"), "utf8");
  const sri = async (path) => {
    const buf = await readFile(join(DIST, normalize(path)));
    return `sha384-${createHash("sha384").update(buf).digest("base64")}`;
  };
  for (const m of [...html.matchAll(/<script type="module" crossorigin src="([^"]+)"><\/script>/g)]) {
    html = html.replace(m[0], `<script type="module" crossorigin nonce="${nonce}" integrity="${await sri(m[1])}" src="${m[1]}"></script>`);
  }
  for (const m of [...html.matchAll(/<link rel="stylesheet" crossorigin href="([^"]+)">/g)]) {
    html = html.replace(m[0], `<link rel="stylesheet" crossorigin nonce="${nonce}" integrity="${await sri(m[1])}" href="${m[1]}">`);
  }
  res.writeHead(200, { ...securityHeaders(nonce), "Content-Type": TYPES[".html"] });
  res.end(html);
}

async function serveStatic(res, path) {
  const file = resolve(DIST, `.${normalize(path)}`);
  if (!file.startsWith(DIST + sep)) return send(res, 404, { error: "not found" });
  try {
    const buf = await readFile(file);
    res.writeHead(200, { ...securityHeaders(randomBytes(16).toString("base64")), "Content-Type": TYPES[extname(file)] ?? "application/octet-stream" });
    res.end(buf);
  } catch {
    send(res, 404, { error: "not found" });
  }
}

async function handleApi(req, res, url) {
  const path = url.pathname;
  const method = req.method;
  // 與 titania 相同的請求檢查 (Sec-Fetch-Site、Origin、CSRF、Content-Type)
  if (req.headers["sec-fetch-site"] !== "same-origin") return send(res, 403, { error: "cross-site" });
  const poll = pollHeader(req);
  state.requests.push({ method, path, poll });
  const delay = state.delays.get(`${method} ${path}`);
  if (delay) await sleep(delay);
  if (method === "POST") {
    if (path === "/api/csp-report") {
      state.cspReports.push(await readBody(req).catch(() => null));
      return send(res, 204);
    }
    if (req.headers.origin !== ORIGIN) return send(res, 403, { error: "bad origin" });
    // 位元組完全相等 (不做正規化)
    if (!["application/json", "application/json; charset=utf-8"].includes(req.headers["content-type"] ?? "")) {
      return send(res, 415, { error: "json only" });
    }
  } else if (method !== "GET") {
    return send(res, 405, { error: "method" });
  }

  if (path === "/api/login" && method === "POST") {
    const b = await readBody(req);
    if (b.user !== USER || b.password !== PASSWORD) return send(res, 401, { error: "invalid user or password" });
    const sid = randomBytes(32).toString("hex");
    const csrf = randomBytes(32).toString("hex");
    state.sessions.set(sid, { csrf, last: clock() });
    return send(res, 200, { csrf }, { "Set-Cookie": `${COOKIE}=${sid}; HttpOnly; SameSite=Strict; Path=/` });
  }

  // login 與 csp-report 以外：cookie 與 X-Uran-CSRF 兩者都要 (GET 也一樣)
  if (poll === null) return send(res, 400, { error: "invalid X-Uran-Poll header" });
  const sid = cookieSid(req);
  if (!sid) return send(res, 401, { error: "unauthorized" });
  const session = state.sessions.get(sid);
  if (!tokenOk(req, session.csrf)) return send(res, 403, { error: "invalid CSRF token" });
  // 背景輪詢不延長閒置時間
  if (!poll) session.last = clock();

  if (path === "/api/session" && method === "GET") return send(res, 200, { user: USER });
  if (path === "/api/logout" && method === "POST") {
    state.sessions.delete(sid);
    return send(res, 200, {}, { "Set-Cookie": `${COOKIE}=; Max-Age=0; Path=/`, "Clear-Site-Data": '"cache", "storage"' });
  }
  if (path === "/api/overview") return send(res, 200, overview());
  if (path === "/api/agents") return send(res, 200, agents());
  if (path === "/api/tasks" && method === "GET") {
    const open = url.searchParams.get("status") !== "all";
    return send(res, 200, state.tasks.filter((t) => !open || t.status === "queued" || t.status === "claimed"));
  }
  if (path === "/api/tasks" && method === "POST") {
    const b = await readBody(req);
    if (typeof b.title !== "string" || b.title.length === 0) return send(res, 400, { error: "invalid title", field: "title" });
    if (b.title === "server-reject") return send(res, 400, { error: "rejected by server", field: "title" });
    const id = state.nextTask++;
    state.tasks.unshift({ id, title: b.title, body: b.body ?? "", status: "queued", source: "user", agent: null, untrusted: false, created: iso(0), updated: iso(0) });
    return send(res, 200, { id });
  }
  let m = /^\/api\/tasks\/(\d+)\/cancel$/.exec(path);
  if (m && method === "POST") {
    const t = state.tasks.find((x) => x.id === Number(m[1]));
    if (!t) return send(res, 404, { error: "not found" });
    t.status = "cancelled";
    return send(res, 200, {});
  }
  if (path === "/api/approvals" && method === "GET") {
    const pending = url.searchParams.get("status") !== "all";
    return send(res, 200, state.approvals.filter((a) => !pending || a.status === "pending"));
  }
  m = /^\/api\/approvals\/(\d+)\/(approve|deny)$/.exec(path);
  if (m && method === "POST") {
    const a = state.approvals.find((x) => x.id === Number(m[1]));
    if (!a || a.status !== "pending") return send(res, 409, { error: "not pending" });
    a.status = m[2] === "approve" ? "approved" : "denied";
    return send(res, 200, {});
  }
  if (path === "/api/system") return send(res, 200, system());
  if (path === "/api/agents/usage") return send(res, 200, usage());
  if (path === "/api/agents/todos" && method === "GET") return send(res, 200, agentTodos());
  m = /^\/api\/tasks\/(\d+)\/events$/.exec(path);
  if (m && method === "GET") {
    const t = state.tasks.find((x) => x.id === Number(m[1]));
    if (!t) return send(res, 409, { error: `task ${m[1]} does not exist` });
    return send(res, 200, {
      events: [
        { ts: t.created, actor: t.source, event: "added" },
        ...(t.agent ? [{ ts: t.updated, actor: t.agent, event: "claimed" }] : []),
      ],
      url: t.source === "gitlab" ? "https://gitlab.example.com/group/app/-/merge_requests/34" : null,
    });
  }
  if (path === "/api/auto" && method === "GET") return send(res, 200, autoView());
  if (path === "/api/auto/start" && method === "POST") {
    const b = await readBody(req);
    if (!Number.isInteger(b.minutes) || b.minutes < 1 || b.minutes > 1440) return send(res, 400, { error: "invalid value", field: "minutes" });
    state.auto.until = Date.now() + b.minutes * 60_000;
    return send(res, 200, {});
  }
  if (path === "/api/auto/stop" && method === "POST") {
    if (state.auto.until === null) return send(res, 409, { error: "auto mode is off" });
    state.auto.until = null;
    return send(res, 200, {});
  }
  if (path === "/api/audit/summary") {
    return send(res, 200, { tool_calls: 412, tool_failures: 7, rejected_tools: 3, egress: 1290, egress_blocked: 15, package_requests: 88, package_denied: 4, unparsed: 0, missing: [] });
  }
  if (path === "/api/audit/records") {
    const kind = url.searchParams.get("kind");
    if (!["tools", "rejected", "hosts", "packages"].includes(kind)) return send(res, 400, { error: "invalid value", field: "kind" });
    const agent = url.searchParams.get("agent") ?? "";
    if ((kind === "hosts" || kind === "packages") && agent !== "") return send(res, 409, { error: "hosts and packages cannot be filtered by agent" });
    const size = Number(url.searchParams.get("size"));
    const page = Number(url.searchParams.get("page"));
    const q = url.searchParams.get("q") ?? "";
    const all = records(kind).filter((r) => (agent === "" || r.agent === agent) && (q === "" || JSON.stringify(r).toLowerCase().includes(q.toLowerCase())));
    return send(res, 200, { entries: all.slice((page - 1) * size, page * size), total: all.length });
  }
  if (path === "/api/audit/host") {
    const size = Number(url.searchParams.get("size"));
    const page = Number(url.searchParams.get("page"));
    const q = url.searchParams.get("q") ?? "";
    const category = url.searchParams.get("category");
    const event = url.searchParams.get("event") ?? "";
    const cat = (e) => (e.event.startsWith("web_log") ? "logins" : e.event === "web_view" ? "views" : "changes");
    const all = hostAudit(category).filter(
      (e) =>
        (category === "all" || (category === "main" ? cat(e) !== "views" : cat(e) === category)) &&
        (event === "" || e.event === event) &&
        (q === "" || e.event.includes(q) || e.summary.includes(q)),
    );
    return send(res, 200, { entries: all.slice((page - 1) * size, page * size), total: all.length });
  }
  if (path === "/api/pending") {
    return send(res, 200, [
      { kind: "image_stale", count: 9 },
      { kind: "proposals", count: 1 },
      ...(state.learn.state === "review" ? [{ kind: "learn_review", count: 1 }] : []),
    ]);
  }
  if (path === "/api/logs") {
    const service = url.searchParams.get("service");
    const lines = Number(url.searchParams.get("lines"));
    return send(res, 200, { lines: Array.from({ length: Math.min(lines, 40) }, (_, i) => `${iso(-40 + i)} ${service} line ${i + 1}${i === 3 ? " token=[secret]" : ""}`) });
  }
  if (path === "/api/learn" && method === "GET") {
    const l = state.learn;
    return send(res, 200, { state: l.state, started_ms: l.state === "off" ? null : l.started, until_ms: l.state === "off" ? null : l.until });
  }
  if (path === "/api/learn/start" && method === "POST") {
    const b = await readBody(req);
    if (state.learn.state !== "off") return send(res, 409, { error: "package learn mode is already active" });
    state.learn = { state: "active", started: Date.now(), until: Date.now() + b.minutes * 60_000 };
    // 測試用：59 分鐘時模仿「已開始，但重啟 portia 失敗」(狀態已改變，仍回錯誤)
    if (b.minutes === 59) return send(res, 409, { error: "learn mode is on, but restarting portia failed; see the daemon log" });
    return send(res, 200, {});
  }
  if (path === "/api/learn/stop" && method === "POST") {
    state.learn = { ...state.learn, state: "review", until: Date.now() };
    return send(res, 200, {});
  }
  if (path === "/api/learn/review" && method === "GET") return send(res, 200, state.learned);
  if (path === "/api/learn/apply" && method === "POST") {
    const b = await readBody(req);
    for (const p of b.packages) state.packages.push(p);
    state.learnApplied.push(b.packages);
    state.learn = { state: "off", started: null, until: null };
    return send(res, 200, {});
  }
  if (path === "/api/sessions" && method === "GET") {
    const others = [...state.sessions.keys()].filter((k) => k !== sid);
    return send(res, 200, [
      { current: true, created_ms: now - 3_600_000, last_ms: Date.now() },
      ...others.map(() => ({ current: false, created_ms: now - 86_400_000, last_ms: now - 600_000 })),
    ]);
  }
  if (path === "/api/sessions/revoke-others" && method === "POST") {
    let n = 0;
    for (const k of [...state.sessions.keys()]) if (k !== sid) (state.sessions.delete(k), n++);
    return send(res, 200, { revoked: n });
  }
  if (path === "/api/audit") {
    const source = url.searchParams.get("source") === "tasks" ? "tasks" : "host";
    const page = Number(url.searchParams.get("page") ?? 1);
    // 與 titania 相同：size 必填，只接受 20、50、100 (重複的參數也拒絕)
    const sizes = url.searchParams.getAll("size");
    if (sizes.length !== 1 || !["20", "50", "100"].includes(sizes[0])) return send(res, 400, { error: "invalid value", field: "size" });
    const size = Number(sizes[0]);
    const q = url.searchParams.get("q") ?? "";
    const all = auditEntries(source).filter((e) => q === "" || e.event.includes(q) || e.summary.includes(q));
    return send(res, 200, { entries: all.slice((page - 1) * size, page * size), total: all.length });
  }
  if (path === "/api/settings/network" && method === "GET") return send(res, 200, state.network);
  if (path === "/api/settings/network" && method === "POST") {
    const b = await readBody(req);
    if (b.domain === "blocked.example.com") return send(res, 400, { error: "domain rejected", field: "domain" });
    const domain = b.include_subdomains ? `.${b.domain}` : b.domain;
    state.network.push({ domain, include_subdomains: !!b.include_subdomains });
    return send(res, 200, {});
  }
  if (path === "/api/settings/network/remove" && method === "POST") {
    const b = await readBody(req);
    state.network = state.network.filter((n) => n.domain !== b.domain);
    return send(res, 200, {});
  }
  if (path === "/api/settings/packages" && method === "GET") return send(res, 200, state.packages);
  if (path === "/api/settings/packages" && method === "POST") {
    const b = await readBody(req);
    state.packages.push({ ecosystem: b.ecosystem, name: b.name });
    return send(res, 200, {});
  }
  if (path === "/api/settings/packages/remove" && method === "POST") {
    const b = await readBody(req);
    state.packages = state.packages.filter((p) => !(p.ecosystem === b.ecosystem && p.name === b.name));
    return send(res, 200, {});
  }
  if (path === "/api/settings/secrets" && method === "GET") return send(res, 200, state.secrets);
  if (path === "/api/settings/version" && method === "GET")
    return send(res, 200, {
      uran: "0.1.0",
      claude_code: "2.1.335",
      playwright: "1.65.1",
      chromium: null,
      agent_image_built_ms: Date.now() - 9 * 86400000,
      agent_image_stale_days: 9,
    });
  if (path === "/api/settings/secrets" && method === "POST") {
    const b = await readBody(req);
    if (!WEB_SECRETS.includes(b.name)) return send(res, 400, { error: "invalid value", field: "name" });
    if (typeof b.value !== "string" || !/^[\x21-\x7e]{1,4095}$/.test(b.value)) return send(res, 400, { error: "invalid value", field: "value" });
    const s = state.secrets.find((x) => x.name === b.name);
    s.set = true;
    s.updated = iso(0);
    state.secretWrites.push(b.name);
    return send(res, 200, {});
  }
  if (path === "/api/settings/config" && method === "GET") {
    const entries = [...state.config].map(([key, value]) => ({ key, value, writable: !READ_ONLY.has(key), pending: state.pending.has(key) }));
    return send(res, 200, { entries });
  }
  if (path === "/api/settings/config" && method === "POST") {
    const b = await readBody(req);
    const changes = Array.isArray(b.changes) ? b.changes : [];
    // 與 core 相同：全部檢查通過才寫入
    for (const c of changes) {
      if (!state.config.has(c.key)) return send(res, 400, { error: "unknown setting", field: "key" });
      if (READ_ONLY.has(c.key)) return send(res, 409, { error: `${c.key} cannot be changed from the WebUI` });
      if (c.key === "agent.cpus" && c.value === "999") return send(res, 409, { error: "agent.cpus: at most 64" });
      if (c.key === "gitlab.mr.max_related" && c.value !== null && !(c.value >= 1 && c.value <= 20)) return send(res, 409, { error: "gitlab.mr.max_related must be 1..=20" });
    }
    let saved = 0;
    let proposed = 0;
    for (const c of changes) {
      if (CONFIRM.has(c.key)) {
        state.pending.add(c.key);
        proposed++;
      } else {
        state.config.set(c.key, c.value === null ? CONFIG_DEFAULTS[c.key] : c.value);
        saved++;
      }
    }
    return send(res, 200, { saved, proposed });
  }
  if (path === "/api/settings/config/cancel" && method === "POST") {
    const b = await readBody(req);
    if (!state.pending.delete(b.key)) return send(res, 409, { error: "no pending change" });
    return send(res, 200, {});
  }
  return send(res, 404, { error: "not found" });
}

const server = createServer(async (req, res) => {
  try {
    const url = new URL(req.url ?? "/", ORIGIN);
    if (url.pathname === "/healthz") return send(res, 200, {});
    // 測試用：查看收到的 CSP 回報
    if (url.pathname === "/__e2e/csp-reports") return send(res, 200, state.cspReports);
    // 測試用：收到的 Secret 寫入 (只有名稱)
    if (url.pathname === "/__e2e/secret-writes") return send(res, 200, state.secretWrites);
    // 測試用：白名單、學習模式與 auto 回到初始值 (會改變它們的測試結束後呼叫)
    if (url.pathname === "/__e2e/reset") {
      state.network = structuredClone(INITIAL.network);
      state.packages = structuredClone(INITIAL.packages);
      state.learn = structuredClone(INITIAL.learn);
      state.auto = structuredClone(INITIAL.auto);
      return send(res, 200, {});
    }
    // 測試用：白名單與學習模式的狀態
    // 測試用：auto 是否可以啟動 (?ready=0|1)
    if (url.pathname === "/__e2e/auto") {
      state.auto.ready = url.searchParams.get("ready") !== "0";
      return send(res, 200, {});
    }
    if (url.pathname === "/__e2e/lists") return send(res, 200, { network: state.network, packages: state.packages, learnApplied: state.learnApplied, auto: state.auto });
    // 測試用：收到的 API 請求紀錄 (?clear=1 清空)、讓伺服器時間往前走
    if (url.pathname === "/__e2e/requests") {
      const list = state.requests;
      if (url.searchParams.get("clear") === "1") state.requests = [];
      return send(res, 200, list);
    }
    // 測試用：設定 API 的回應延遲 (?method=POST&path=/api/tasks&ms=800；ms=0 取消)
    if (url.pathname === "/__e2e/delay") {
      if (url.searchParams.get("clear") === "1") {
        state.delays.clear();
        return send(res, 200, {});
      }
      const key = `${url.searchParams.get("method") ?? "GET"} ${url.searchParams.get("path") ?? ""}`;
      const ms = Number(url.searchParams.get("ms") ?? 0);
      if (ms > 0) state.delays.set(key, Math.min(ms, 10_000));
      else state.delays.delete(key);
      return send(res, 200, {});
    }
    if (url.pathname === "/__e2e/advance") {
      clockOffset += Number(url.searchParams.get("ms") ?? 0);
      return send(res, 200, {});
    }
    if (url.pathname.startsWith("/api/")) return await handleApi(req, res, url);
    if (req.method !== "GET") return send(res, 405, { error: "method" });
    if (url.pathname === "/" || url.pathname === "/index.html") return await serveIndex(res);
    return await serveStatic(res, url.pathname);
  } catch (e) {
    send(res, e.status ?? 500, { error: String(e.message ?? e) });
  }
});

server.listen(PORT, "localhost", () => {
  process.stdout.write(`e2e server on ${ORIGIN}\n`);
});

// localhost 其他 port 的伺服器：記錄收到的 Cookie header，以 /__recorded 回傳
const recorded = [];
const other = createServer((req, res) => {
  if (req.url === "/__recorded") {
    res.writeHead(200, { "Content-Type": "application/json" });
    return res.end(JSON.stringify(recorded));
  }
  recorded.push({ url: req.url, cookie: req.headers.cookie ?? null });
  res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
  res.end("<!doctype html><title>other</title><p>other local server</p>");
});
other.listen(OTHER_PORT, "localhost");
