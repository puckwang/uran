// 瀏覽器畫面 (docs/web/chats.md「瀏覽器畫面」)：把 `URAN_SESSION` 為 argv[2] 的 session 正在用的 Chromium 畫面
// 逐行以 JSON 寫到 stdout。core 在使用者打開畫面時才以 `exec -i` 執行。
//
//   {"open":true,"tabs":[{"id","url","title"}…],"shown":<id>,"picked":…,"held":…,"holdable":…,"data":"<base64 JPEG>"}   新畫面
//   同上但沒有 data                                                                                只有分頁變了
//   {"open":false}                                                                                 沒有瀏覽器
//
// stdin 每次輪詢收到一行：空的，或使用者選的分頁 (id，或 `latest`：最後開的)。另有：
//   {"hold":true|false}                 接手、交還
//   {"tab":<id>,"input":[…]}            接手時的操作 (格式由 core 檢查)；畫面已換成別的分頁時不做
//
// 接手：以 SIGSTOP 停住啟動 Chromium 的程式 (Playwright)，它就送不出操作；交還時 SIGCONT。Playwright 要新的分頁與
// 跨網站的 iframe 等它處理才載入：出現時讓它繼續 PULSE_MS。只防 Agent 同時操作，
// 不是安全邊界：Agent 是同一個使用者，可以自己恢復。輸入的內容可能是密碼：不寫到任何地方。
//
// stdin 關閉或 10 秒沒收到就結束 (容器引擎的 client 結束時，容器內的程序不會自己結束)。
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
const MAX_INPUT = 256 * 1024;
const SHOT = { format: "jpeg", quality: 60, maxWidth: 1280, maxHeight: 1280 };

let idle = setTimeout(() => process.exit(0), IDLE_MS);
let input = "";
// 一個字可能分在兩次讀到
process.stdin.setEncoding("utf8");
process.stdin.on("data", (d) => {
  clearTimeout(idle);
  idle = setTimeout(() => process.exit(0), IDLE_MS);
  const lines = (input + d).split("\n");
  input = lines.pop();
  if (input.length > MAX_INPUT) process.exit(1);
  for (const l of lines) if (l.startsWith("{")) act(JSON.parse(l));
  const choice = lines.findLast((l) => l === "latest" || /^[0-9A-F]{32}$/.test(l));
  if (choice === undefined) return;
  picked = choice === "latest" ? null : choice;
  pick();
});
process.stdin.on("end", () => process.exit(0));
// 怎麼結束都要讓 Agent 繼續
process.on("exit", () => hold(false));
for (const s of ["SIGTERM", "SIGINT", "SIGHUP"]) process.on(s, () => process.exit(0));
process.stdout.on("error", () => process.exit(0));
// 寫不出去 (core 沒在讀) 時丟掉畫面，不在記憶體裡累積
let blocked = false;
process.stdout.on("drain", () => (blocked = false));
const print = (o) => {
  if (!blocked) blocked = !process.stdout.write(JSON.stringify(o) + "\n");
};

const ofSession = (pid) => fs.readFileSync(`/proc/${pid}/environ`, "utf8").split("\0").includes(`URAN_SESSION=${session}`);

/** 操作這個 Chromium 的程式：以 --remote-debugging-pipe 啟動它的上層。找不到 (已結束、不是同一個 session) 時為 null */
function driver(pid, args) {
  if (!args.some((a) => a.startsWith("--remote-debugging-pipe"))) return null;
  try {
    const up = Number(/^PPid:\s+([0-9]+)$/m.exec(fs.readFileSync(`/proc/${pid}/status`, "utf8"))?.[1]);
    return up > 1 && ofSession(up) ? up : null;
  } catch {
    return null;
  }
}

/** 這個 session 的 Chromium：user-data-dir 的 DevToolsActivePort 有 port 與路徑 */
function browsers() {
  const out = [];
  for (const pid of fs.readdirSync("/proc")) {
    if (!/^[0-9]+$/.test(pid)) continue;
    try {
      const args = fs.readFileSync(`/proc/${pid}/cmdline`, "utf8").split("\0");
      if (!args.some((a) => a.startsWith("--remote-debugging-port")) || args.some((a) => a.startsWith("--type="))) continue;
      if (!ofSession(pid)) continue;
      const dir = args.find((a) => a.startsWith("--user-data-dir="))?.slice(16);
      const [port, path] = fs.readFileSync(`${dir}/DevToolsActivePort`, "utf8").split("\n");
      if (/^[0-9]{1,5}$/.test(port) && /^\/devtools\/browser\/[0-9a-f-]+$/.test(path)) out.push({ url: `ws://127.0.0.1:${port}${path}`, driver: driver(pid, args) });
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
const drivers = new Map(); // 瀏覽器的網址 → 操作它的程式
let held = false; // 使用者接手中
let stopped = new Set();
let down = null; // 按著滑鼠左鍵的分頁與位置

const signal = (pid, name) => {
  try {
    process.kill(pid, name);
  } catch {
    // 已結束
  }
};
const holdable = () => shown !== null && (drivers.get(shown.browser) ?? null) !== null;

/** 停住這個 session 所有操作瀏覽器的程式 (接手後才啟動的由 scan 停住) */
function freeze() {
  for (const pid of drivers.values()) {
    if (pid === null || stopped.has(pid)) continue;
    signal(pid, "SIGSTOP");
    stopped.add(pid);
  }
}

function hold(on) {
  if (on && !holdable()) return;
  held = on;
  if (on) return freeze();
  release();
  clearTimeout(pulse);
  pulse = null;
  for (const pid of stopped) signal(pid, "SIGCONT");
  stopped = new Set();
}

const PULSE_MS = 200;
let pulse = null;
let again = false;
/** 有新的分頁或 iframe：讓 Playwright 處理它。連續出現時中間仍停住一段 */
function nudge() {
  if (!held) return;
  if (pulse !== null) {
    again = true;
    return;
  }
  again = false;
  for (const pid of stopped) signal(pid, "SIGCONT");
  pulse = setTimeout(() => {
    for (const pid of stopped) signal(pid, "SIGSTOP");
    pulse = setTimeout(() => {
      pulse = null;
      if (again) nudge();
    }, PULSE_MS / 2);
  }, PULSE_MS);
}

/** 頁面以為還按著時放開 */
function release() {
  if (down === null) return;
  const { p, session, at } = down;
  down = null;
  p.send("Input.dispatchMouseEvent", { type: "mouseReleased", ...at, button: "left", buttons: 0, clickCount: 1 }, session);
}

// Windows 的 virtual key code
const KEYS = { Enter: 13, Tab: 9, Backspace: 8, Delete: 46, Escape: 27, ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40, Home: 36, End: 35, PageUp: 33, PageDown: 34, a: 65 };

function act(o) {
  if (typeof o.hold === "boolean") {
    hold(o.hold);
    return tell();
  }
  const p = shown;
  if (!held || p === null || p.id !== o.tab || !p.session || !p.size) return;
  const send = (method, params) => p.send(method, params, p.session);
  const at = (e) => ({ x: (e.x / 10_000) * p.size.w, y: (e.y / 10_000) * p.size.h });
  const mouse = (type, e, more) => send("Input.dispatchMouseEvent", { type, ...at(e), ...more });
  for (const e of o.input) {
    if (e.type === "move") mouse("mouseMoved", e, down === null ? {} : { button: "left", buttons: 1 });
    else if (e.type === "down") {
      release();
      down = { p, session: p.session, at: at(e) };
      mouse("mousePressed", e, { button: "left", buttons: 1, clickCount: e.count });
    } else if (e.type === "up") {
      if (down === null) continue;
      down = null;
      mouse("mouseReleased", e, { button: "left", buttons: 0, clickCount: e.count });
    } else if (e.type === "wheel") mouse("mouseWheel", e, { deltaX: e.dx, deltaY: e.dy });
    else if (e.type === "text") send("Input.insertText", { text: e.text });
    else if (e.type === "key") {
      const key = { key: e.key, code: e.key === "a" ? "KeyA" : e.key, windowsVirtualKeyCode: KEYS[e.key], modifiers: (e.ctrl ? 2 : 0) + (e.shift ? 8 : 0) };
      const enter = e.key === "Enter" && !e.ctrl;
      send("Input.dispatchKeyEvent", { type: enter ? "keyDown" : "rawKeyDown", ...key, ...(enter ? { text: "\r" } : {}) });
      send("Input.dispatchKeyEvent", { type: "keyUp", ...key });
    }
  }
}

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
    drivers.delete(url);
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
    if (method === "Target.targetCreated") nudge();
    if ((method === "Target.targetCreated" || method === "Target.targetInfoChanged") && info.type === "page") {
      const p = pages.get(key) ?? { key, ws, send, browser: url, id: info.targetId, order: rank(info.targetId), session: null };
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
        shown.size = { w: params.metadata.deviceWidth, h: params.metadata.deviceHeight };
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
    held,
    holdable: holdable(),
  };
}

/** 看使用者選的分頁；沒有選，或它已關閉時看最後開的 */
function pick() {
  const all = sorted();
  const next = all.find((p) => p.id === picked) ?? all[0] ?? null;
  if (next === shown) return;
  release();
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
  for (const b of browsers()) {
    drivers.set(b.url, b.driver);
    if (open.has(b.url)) continue;
    connect(b.url);
    // 上一次沒能交還就被強制結束：讓它繼續
    if (!held && b.driver !== null) signal(b.driver, "SIGCONT");
  }
  if (held) freeze();
  for (const send of open.values()) send("Target.getTargets");
  const now = pages.size > 0;
  if (!now && was !== false) print({ open: false });
  was = now;
  if (!now && held) hold(false);
  tell();
}

/** 畫面沒動但分頁變了 (開關、換網址)，或接手、交還：只送這些。剛換分頁、還沒有畫面時不送 */
function tell() {
  if (shown === null || framed !== shown) return;
  const line = tabs();
  const text = JSON.stringify(line);
  if (text === told || blocked) return;
  told = text;
  print(line);
}
scan();
setInterval(scan, SCAN_MS);
