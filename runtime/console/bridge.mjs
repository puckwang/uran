// 手機遙控台的 MCP 轉接：只搬位元組，tool 都在主機的 core (core/src/commands/console.rs)。
//   serve：core 以 `exec -i` 執行；stdin、stdout 每行一則 {"c": 連線, "open"|"close": true} 或 {"c": 連線, "m": "<一行 MCP>"}
//   mcp：Claude Code 啟動的 stdio MCP server；接到 serve 的 socket，斷線時回答等待中的呼叫並重新連線
import { createServer, connect } from "node:net";
import { chmodSync, unlinkSync } from "node:fs";
import { createInterface } from "node:readline";

const SOCKET = process.env.URAN_CONSOLE_SOCKET ?? "/tmp/uran-console.sock";
// 一行的上限：大於 core 接受的，超過的由 core 拒絕
const MAX_LINE = 2 * 1024 * 1024;

/** 以換行切開；一行超過上限時關閉連線 */
function lines(stream, onLine) {
  let rest = "";
  stream.setEncoding("utf8");
  stream.on("data", (chunk) => {
    const parts = (rest + chunk).split("\n");
    rest = parts.pop();
    for (const p of parts) if (p.trim() !== "") onLine(p);
    if (rest.length > MAX_LINE) stream.destroy();
  });
}

function serve() {
  const clients = new Map();
  let next = 1;
  const up = (m) => process.stdout.write(`${JSON.stringify(m)}\n`);
  try {
    unlinkSync(SOCKET);
  } catch (e) {
    if (e.code !== "ENOENT") throw e;
  }
  const server = createServer((s) => {
    const c = next++;
    clients.set(c, s);
    up({ c, open: true });
    lines(s, (m) => up({ c, m }));
    s.on("error", () => {});
    s.on("close", () => {
      clients.delete(c);
      up({ c, close: true });
    });
  });
  server.on("error", (e) => {
    console.error(`console bridge: ${e.message}`);
    process.exit(1);
  });
  server.listen(SOCKET, () => chmodSync(SOCKET, 0o600));
  createInterface({ input: process.stdin })
    .on("line", (line) => {
      const { c, m } = JSON.parse(line);
      clients.get(c)?.write(`${m}\n`);
    })
    .on("close", () => process.exit(0));
}

function mcp() {
  /** 還沒回答的請求 (JSON 編碼的 id) */
  const waiting = new Set();
  /** 還沒連上時先留著 */
  let queue = [];
  let socket = null;
  const down = (line) => process.stdout.write(`${line}\n`);
  const fail = (id, message) => down(JSON.stringify({ jsonrpc: "2.0", id, error: { code: -32000, message } }));
  const AWAY = "uran is not reachable right now (it may be restarting) and nothing was done; try again in a few seconds";
  const LOST = "the connection to uran was lost (it may be restarting), so it is not known whether this was done. For wait_for_updates call it again; for anything else check with read_chat or list_pending first, and do not simply repeat it";
  const dial = () => {
    const s = connect(SOCKET);
    s.on("connect", () => {
      socket = s;
      for (const line of queue) s.write(`${line}\n`);
      queue = [];
    });
    lines(s, (line) => {
      try {
        const { id } = JSON.parse(line);
        if (id !== undefined) waiting.delete(JSON.stringify(id));
      } catch {
        return;
      }
      down(line);
    });
    s.on("error", () => {});
    s.on("close", () => {
      if (socket === s) {
        socket = null;
        // 已經送出的不重送：不知道有沒有執行過
        for (const id of waiting) fail(JSON.parse(id), LOST);
        waiting.clear();
      }
      setTimeout(dial, 1000);
    });
  };
  createInterface({ input: process.stdin })
    .on("line", (line) => {
      let m;
      try {
        m = JSON.parse(line);
      } catch {
        return;
      }
      if (m.id !== undefined && m.method !== undefined) waiting.add(JSON.stringify(m.id));
      if (socket) socket.write(`${line}\n`);
      // initialize 與 tools/list 等 core 接上；tool 立即回答，不讓使用者一直等
      else if (m.method === "tools/call") {
        waiting.delete(JSON.stringify(m.id));
        fail(m.id, AWAY);
      } else queue.push(line);
    })
    .on("close", () => process.exit(0));
  dial();
}

const mode = process.argv[2];
if (mode === "serve") serve();
else if (mode === "mcp") mcp();
else {
  console.error("usage: bridge.mjs serve|mcp");
  process.exit(2);
}
