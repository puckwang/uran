// C# language server 的啟動程式 (plugin.json 以 image 內建的 node 執行)，轉送 Claude Code 與 roslyn-language-server 的訊息。
//
// 不用 server 的 --autoLoadProjects：工作目錄的最上層沒有唯一的 solution 時 (uran 的 repo 都在 /workspace/<agent> 的下一層)，
// 它會掃描整個工作目錄找 .csproj，跟著 symlink 走，掃完前不回應任何查詢；node_modules 的套件互相 symlink 時掃不完，
// 每次查詢都逾時。改成查到哪個 .cs 檔，才往上層找它的 solution 或專案來載入；載入過的留著，可以在多個 repo 之間切換。
// 載入完成前收到的訊息先留著 (否則只找得到已載入的部分)，從第一則起最多 45 秒 (Claude Code 等 60 秒就算逾時)
"use strict";
const { spawn } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");
const { fileURLToPath, pathToFileURL } = require("node:url");

const SERVER = "/opt/uran/lsp/csharp/server/roslyn-language-server";
const HOLD_MS = 45_000;
const MAX_SOLUTION_BYTES = 8 * 1024 * 1024;

/** 逐則取出 LSP 訊息：handle(訊息, 原始的 bytes)。header 看不懂時丟出錯誤 */
function reader(handle) {
  let chunks = [];
  let size = 0;
  let need = 0;
  return (data) => {
    chunks.push(data);
    size += data.length;
    // 大的訊息分成很多段：收齊才接起來
    if (size < need) return;
    let buf = Buffer.concat(chunks);
    need = 0;
    for (;;) {
      const end = buf.indexOf("\r\n\r\n");
      if (end < 0) break;
      const length = /^Content-Length: *(\d+) *$/im.exec(buf.toString("latin1", 0, end));
      if (!length) throw new Error("LSP message without Content-Length");
      const total = end + 4 + Number(length[1]);
      if (buf.length < total) {
        need = total;
        break;
      }
      handle(JSON.parse(buf.toString("utf8", end + 4, total)), buf.subarray(0, total));
      buf = buf.subarray(total);
    }
    chunks = [buf];
    size = buf.length;
  };
}

function frame(message) {
  const body = Buffer.from(JSON.stringify(message));
  return Buffer.concat([Buffer.from(`Content-Length: ${body.length}\r\n\r\n`), body]);
}

/**
 * server 結束了一次載入：完成的通知，或讀不了 solution (格式錯誤等) 而沒有通知的錯誤。後者只有紀錄可看，
 * 處理訊息時的例外沒有分類 (`[solution/open]  …`)；個別專案載入失敗的有分類，之後仍會通知完成
 */
function finished(message) {
  if (message.method === "workspace/projectInitializationComplete") return true;
  const { type, message: text } = message.params ?? {};
  return message.method === "window/logMessage" && type === 1 && /^\[(solution|project)\/open\]  /.test(text);
}

/** `file:` 的 URI 對應的路徑；其他的為 null */
function localPath(uri) {
  try {
    return path.resolve(fileURLToPath(uri));
  } catch {
    return null;
  }
}

/** 資料夾內符合的一般檔案 (依名稱排序)；讀不到時為空 */
function files(dir, pattern) {
  try {
    return fs
      .readdirSync(dir, { withFileTypes: true })
      .filter((e) => e.isFile() && pattern.test(e.name))
      .map((e) => path.join(dir, e.name))
      .sort();
  } catch {
    return [];
  }
}

/** solution 列出的專案 (絕對路徑，小寫；.sln 的路徑以 `\` 分隔，.slnx 是 XML) */
function listed(solution) {
  try {
    if (fs.statSync(solution).size > MAX_SOLUTION_BYTES) return [];
    const text = fs.readFileSync(solution, "utf8").replaceAll("\\", "/").replaceAll("&amp;", "&");
    return Array.from(text.matchAll(/"([^"\r\n]+\.csproj)"/gi), (m) =>
      path.resolve(path.dirname(solution), m[1]).toLowerCase(),
    );
  } catch {
    return [];
  }
}

/**
 * 查 `file` 時要載入的 solution：列出它的專案的之中，專案最多的 (找得到最多引用；一樣多時取近的)。沒有時是專案本身；
 * 上層沒有專案的檔案 (多個專案共用的原始碼) 用專案最多的 solution。
 * 只看 `file` 到 `root` 之間的各層資料夾，不往下找；不在 `root` 內或都沒有時為 null
 */
function target(root, file) {
  const inside = path.relative(root, file);
  if (!inside || inside.startsWith("..") || path.isAbsolute(inside)) return null;
  let projects = [];
  const solutions = [];
  for (let dir = path.dirname(file); ; dir = path.dirname(dir)) {
    if (!projects.length) projects = files(dir, /\.csproj$/i);
    solutions.push(...files(dir, /\.slnx?$/i));
    if (dir === root) break;
  }
  const wanted = projects.map((p) => p.toLowerCase());
  let best = null;
  let most = 0;
  for (const solution of solutions) {
    const all = listed(solution);
    if (all.length > most && (!wanted.length || wanted.some((p) => all.includes(p)))) [best, most] = [solution, all.length];
  }
  if (best) return { solution: best };
  return projects.length ? { project: projects[0] } : null;
}

/** 檔案修改的時間；讀不到時為 0 */
function modified(file) {
  try {
    return fs.statSync(file).mtimeMs;
  } catch {
    return 0;
  }
}

function main() {
  const server = spawn(SERVER, process.argv.slice(2), { stdio: ["pipe", "pipe", "inherit"] });
  const opened = new Map(); // 載入過的 solution 或專案 → 當時的修改時間 (改過就再載入，才有新加入的專案)
  let root = null;
  let loading = 0; // 還在等的載入
  let late = 0; // 等了 45 秒不再等、還沒完成的載入
  let held = []; // 載入中收到的訊息，依序
  let timer = null;

  const toServer = (bytes) => server.stdin.write(bytes);
  const release = () => {
    clearTimeout(timer);
    timer = null;
    for (const bytes of held.splice(0)) toServer(bytes);
  };
  const load = (uri) => {
    const file = localPath(uri);
    const found = root && file && target(root, file);
    if (!found) return;
    const what = found.solution ?? found.project;
    const time = modified(what);
    if (opened.get(what) === time) return;
    opened.set(what, time);
    const url = pathToFileURL(what).href;
    toServer(
      frame(
        found.solution
          ? { jsonrpc: "2.0", method: "solution/open", params: { solution: url } }
          : { jsonrpc: "2.0", method: "project/open", params: { projects: [url] } },
      ),
    );
    loading++;
  };
  const fromClient = (message, bytes) => {
    if (message.method === "initialize") {
      root = localPath(message.params?.workspaceFolders?.[0]?.uri ?? message.params?.rootUri);
    }
    // 每則都看，不只 didOpen：檔案可能比它的專案或 solution 早建立。載入中也立即送出，不必一個等一個
    if (message.method?.startsWith("textDocument/")) load(message.params?.textDocument?.uri);
    if (message.method === "shutdown" || message.method === "exit") release();
    // 回覆 server 的 (沒有 method) 立即轉送：載入時 server 會等它
    else if (loading && message.method) {
      held.push(bytes);
      timer ??= setTimeout(() => {
        late += loading;
        loading = 0;
        release();
      }, HOLD_MS);
      return;
    }
    toServer(bytes);
  };

  process.stdin.on("data", reader(fromClient));
  process.stdin.on("end", () => server.stdin.end());
  server.stdout.on(
    "data",
    reader((message, bytes) => {
      process.stdout.write(bytes);
      if (!finished(message)) return;
      // 每次載入各結束一次，依載入的順序
      if (late) late--;
      else if (loading && --loading === 0) release();
    }),
  );
  server.stdin.on("error", () => {}); // server 已結束：由 exit 處理
  server.on("error", (e) => {
    console.error(`roslyn-lsp: ${e.message}`);
    process.exit(1);
  });
  server.on("exit", (code) => process.exit(code ?? 1));
  for (const signal of ["SIGTERM", "SIGINT", "SIGHUP"]) process.on(signal, () => server.kill(signal));
}

module.exports = { reader, frame, target };
if (require.main === module) main();
