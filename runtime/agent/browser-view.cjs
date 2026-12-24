// 瀏覽器畫面 (docs/web/chats.md「瀏覽器畫面」)：把 `URAN_SESSION` 為 argv[2] 的 session 正在用的 Chromium 畫面
// 逐行以 JSON 寫到 stdout。只看，不送任何輸入。core 在使用者打開畫面時才以 `exec -i` 執行。
//
//   {"open":true,"tabs":[{"id","url","title"}…],"shown":<id>,"picked":…,"data":"<base64 JPEG>"}   新畫面
//   同上但沒有 data                                                                                只有分頁變了
//   {"open":false}                                                                                 沒有瀏覽器
//
// stdin 每次輪詢收到一行：空的，或使用者選的分頁 (id，或 `latest`：最後開的)。關閉或 10 秒沒收到就結束 (容器引擎的 client 結束時，容器內的程序不會自己結束)。
"use strict";
const fs = require("node:fs");

const session = process.argv[2] ?? "";
if (!/^[0-9a-f]{16}$/.test(session)) process.exit(2);
const IDLE_MS = 10_000;
const SCAN_MS = 300;
// 收到確認才會送下一張：以延後確認限制張數 (每秒約 8 張)
const ACK_MS = 120;
const MAX_DATA = 900 * 1024;
// core 顯示的上限；data: 網址可能有好幾 MB
const MAX_TEXT = 200;
const MAX_TABS = 20;
// 切在 emoji 中間會留下半個字，core 會拒絕整行
const cut = (s) => s.slice(0, MAX_TEXT).toWellFormed();
const SHOT = { format: "jpeg", quality: 60, maxWidth: 1280, maxHeight: 1280 };

let idle = setTimeout(() => process.exit(0), IDLE_MS);
let input = "";
process.stdin.on("data", (d) => {
  clearTimeout(idle);
  idle = setTimeout(() => process.exit(0), IDLE_MS);
  const lines = (input + d).split("\n");
  input = lines.pop().slice(0, 64);
  const choice = lines.findLast((l) => l === "latest" || /^[0-9A-F]{32}$/.test(l));
  if (choice === undefined) return;
  picked = choice === "latest" ? null : choice;
  pick();
});
process.stdin.on("end", () => process.exit(0));
process.stdout.on("error", () => process.exit(0));
// 寫不出去 (core 沒在讀) 時丟掉畫面，不在記憶體裡累積
let blocked = false;
process.stdout.on("drain", () => (blocked = false));
const print = (o) => {
  if (!blocked) blocked = !process.stdout.write(JSON.stringify(o) + "\n");
};

/** 這個 session 的 Chromium：user-data-dir 的 DevToolsActivePort 有 port 與路徑 */
function browsers() {
  const out = [];
  for (const pid of fs.readdirSync("/proc")) {
    if (!/^[0-9]+$/.test(pid)) continue;
    try {
      const args = fs.readFileSync(`/proc/${pid}/cmdline`, "utf8").split("\0");
      if (!args.some((a) => a.startsWith("--remote-debugging-port")) || args.some((a) => a.startsWith("--type="))) continue;
      if (!fs.readFileSync(`/proc/${pid}/environ`, "utf8").split("\0").includes(`URAN_SESSION=${session}`)) continue;
      const dir = args.find((a) => a.startsWith("--user-data-dir="))?.slice(16);
      const [port, path] = fs.readFileSync(`${dir}/DevToolsActivePort`, "utf8").split("\n");
      if (/^[0-9]{1,5}$/.test(port) && /^\/devtools\/browser\/[0-9a-f-]+$/.test(path)) out.push(`ws://127.0.0.1:${port}${path}`);
    } catch {
      // 剛結束、還沒寫好或讀不到的略過
    }
  }
  return out;
}

const open = new Map(); // 瀏覽器的網址 → 送指令
const pages = new Map(); // `<瀏覽器><targetId>` → 分頁，依開啟的順序
let shown = null; // 正在傳的分頁
let picked = null; // 使用者選的分頁 (id)，可能還沒找到；null 為最後開的
let order = 0;

function connect(url) {
  const ws = new WebSocket(url);
  let id = 0;
  // 接上時已開著的分頁 (由新到舊)：targetCreated 的順序不固定，另外由 /json/list 讀
  let known = [];
  const send = (method, params = {}, sessionId) => ws.readyState === 1 && ws.send(JSON.stringify({ id: ++id, method, params, sessionId }));
  open.set(url, send);
  const drop = (key) => {
    pages.delete(key);
    if (shown?.key === key) shown = null;
    if (key.endsWith(picked)) picked = null;
    pick();
  };
  const base = (order += 10_000);
  const rank = (target) => (known.includes(target) ? base - known.indexOf(target) : ++order);
  ws.onopen = async () => {
    try {
      const list = await (await fetch(`${new URL(url.replace("ws:", "http:")).origin}/json/list`)).json();
      known = list.map((t) => t.id);
    } catch {
      // 讀不到時依回報的順序
    }
    send("Target.setDiscoverTargets", { discover: true });
  };
  ws.onclose = () => {
    open.delete(url);
    for (const [key, p] of pages) if (p.ws === ws) drop(key);
  };
  ws.onerror = () => ws.close();
  ws.onmessage = (m) => {
    const { method, params, sessionId, result } = JSON.parse(m.data);
    // Target.getTargets 的回覆：網頁自己改標題時不會有 targetInfoChanged
    for (const t of result?.targetInfos ?? []) {
      const p = pages.get(url + t.targetId);
      if (p) p.title = t.title;
    }
    const info = params?.targetInfo;
    const key = url + (info?.targetId ?? params?.targetId);
    if ((method === "Target.targetCreated" || method === "Target.targetInfoChanged") && info.type === "page") {
      const p = pages.get(key) ?? { key, ws, send, id: info.targetId, order: rank(info.targetId), session: null };
      p.url = info.url;
      p.title = info.title;
      pages.set(key, p);
      pick();
    } else if (method === "Target.targetDestroyed") {
      drop(key);
    } else if (method === "Target.attachedToTarget" && shown?.key === key) {
      shown.session = params.sessionId;
      send("Page.startScreencast", SHOT, params.sessionId);
    } else if (method === "Page.screencastFrame") {
      if (shown?.ws === ws && shown.session === sessionId && params.data.length <= MAX_DATA) {
        framed = shown;
        const line = tabs();
        told = JSON.stringify(line);
        print({ ...line, data: params.data });
      }
      setTimeout(() => send("Page.screencastFrameAck", { sessionId: params.sessionId }, sessionId), ACK_MS);
    }
  };
}

/** 新的在前。沒有網址的 (剛開的，或以 setContent 寫入內容的) 排在有網址的之後 */
function sorted() {
  const blank = (p) => p.url === "about:blank" || p.url === "";
  return [...pages.values()].sort((a, b) => blank(a) - blank(b) || b.order - a.order);
}

/** 分頁清單：正在傳的一定在內 */
function tabs() {
  const all = sorted();
  const list = all.slice(0, MAX_TABS);
  if (!list.includes(shown)) list[MAX_TABS - 1] = shown;
  return {
    open: true,
    tabs: list.map((p) => ({ id: p.id, url: cut(p.url), title: cut(p.title) })),
    shown: shown.id,
    picked: shown.id === picked,
  };
}

/** 看使用者選的分頁；沒有選，或它已關閉時看最後開的 */
function pick() {
  const all = sorted();
  const next = all.find((p) => p.id === picked) ?? all[0] ?? null;
  if (next === shown) return;
  if (shown?.session) shown.send("Target.detachFromTarget", { sessionId: shown.session });
  shown = next;
  if (next === null) return;
  next.session = null;
  next.send("Target.attachToTarget", { targetId: next.id, flatten: true });
}

let framed = null; // 最近一張畫面的分頁
let told = "";
let was = null;
function scan() {
  for (const url of browsers()) if (!open.has(url)) connect(url);
  for (const send of open.values()) send("Target.getTargets");
  const now = pages.size > 0;
  if (!now && was !== false) print({ open: false });
  was = now;
  // 畫面沒動但分頁變了 (開關、換網址)：只送分頁。剛換分頁、還沒有畫面時不送
  if (shown === null || framed !== shown) return;
  const line = tabs();
  const text = JSON.stringify(line);
  if (text === told || blocked) return;
  told = text;
  print(line);
}
scan();
setInterval(scan, SCAN_MS);
