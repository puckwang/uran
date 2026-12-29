// 在 Agent 的容器內開一個 port，連線從 stdin、stdout 交給主機的 uran (格式見 host_forward.rs)
const net = require("net");
const [port, more] = process.argv.slice(1).map(Number);
const DATA = 2, FIN = 3, RESET = 4, CREDIT = 5;
const WINDOW = 1 << 20, CHUNK = 16384, HEADER = 9, MAX = 64;
const all = new Map();
const none = Buffer.alloc(0);
let next = 1;

const send = (kind, id, body) => {
  const h = Buffer.alloc(HEADER);
  h[0] = kind;
  h.writeUInt32BE(id, 1);
  h.writeUInt32BE(body.length, 5);
  process.stdout.write(Buffer.concat([h, body]));
};

const pump = (s) => {
  while (s.credit > 0) {
    const n = Math.min(s.credit, CHUNK, s.sock.readableLength);
    const d = n ? s.sock.read(n) : s.sock.read(0);
    if (!d) return;
    s.credit -= d.length;
    send(DATA, s.id, d);
  }
};

const server = net.createServer({ allowHalfOpen: true, noDelay: true }, (sock) => {
  if (all.size >= MAX) return sock.destroy();
  const s = { id: next, sock, credit: WINDOW, over: false };
  next += 2;
  all.set(s.id, s);
  const p = Buffer.alloc(2);
  p.writeUInt16BE(port);
  send(1, s.id, p);
  let sent = false;
  sock.on("readable", () => pump(s));
  sock.on("end", () => {
    sent = true;
    send(FIN, s.id, none);
  });
  sock.on("error", () => {});
  sock.on("close", () => {
    if (all.delete(s.id) && !(sent && s.over)) send(RESET, s.id, none);
  });
});

const frame = (kind, id, body) => {
  const s = all.get(id);
  if (!s) return;
  if (kind === DATA) {
    const n = Buffer.alloc(4);
    n.writeUInt32BE(body.length);
    s.sock.write(body, (e) => e || send(CREDIT, id, n));
  } else if (kind === FIN) {
    s.over = true;
    s.sock.end();
  } else if (kind === CREDIT) {
    s.credit += body.readUInt32BE(0);
    pump(s);
  } else if (kind === RESET) {
    all.delete(id);
    s.sock.destroy();
  }
};

let rest = none;
process.stdin.on("data", (d) => {
  rest = rest.length ? Buffer.concat([rest, d]) : d;
  while (rest.length >= HEADER) {
    const end = HEADER + rest.readUInt32BE(5);
    if (rest.length < end) break;
    frame(rest[0], rest.readUInt32BE(1), rest.subarray(HEADER, end));
    rest = rest.subarray(end);
  }
});
process.stdin.on("end", () => process.exit(0));
process.stdout.on("error", () => process.exit(0));

let at = port;
server.on("error", () => {
  if (at < Math.min(port + more, 65535)) return server.listen(++at, "127.0.0.1");
  process.stdout.write("busy\n", () => process.exit(1));
});
server.on("listening", () => process.stdout.write(`ok ${at}\n`));
server.listen(at, "127.0.0.1");
