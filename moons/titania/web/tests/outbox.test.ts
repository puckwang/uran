import { afterEach, expect, test } from "vitest";
import type { ChatEvent } from "../src/api/types";
import { arrived, clearOutgoing, outgoing, outgoingOnLeave, retry, send, settle, takeBack, unsentText, type Deliver, type Outgoing } from "../src/lib/outbox";

const tick = () => new Promise((r) => setTimeout(r));
afterEach(clearOutgoing);

/** 手動決定每一則何時結束 */
function wire() {
  const calls: { item: Outgoing; ok: () => void; fail: (why: string) => void }[] = [];
  const deliver: Deliver = (item, { stage }) => {
    stage("sending");
    return new Promise((ok, no) => calls.push({ item, ok, fail: (why) => no(new Error(why)) }));
  };
  return { calls, deliver };
}
const states = (box: string) => outgoing(box).map((x) => [x.text, x.state]);

test("一次送一則，照送出的順序；送到後移除", async () => {
  const { calls, deliver } = wire();
  send("c", { text: "一" }, null, deliver);
  send("c", { text: "二" }, null, deliver);
  await tick();
  expect(states("c")).toEqual([["一", "sending"], ["二", "waiting"]]);
  expect(calls).toHaveLength(1);
  calls[0]!.ok();
  await tick();
  expect(calls.map((c) => c.item.text)).toEqual(["一", "二"]);
  expect(calls[0]!.item.id).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
  calls[1]!.ok();
  await tick();
  expect(outgoing("c")).toEqual([]);
});

test("失敗時留著，後面等著的一起停；重試用同一個編號", async () => {
  const { calls, deliver } = wire();
  send("c", { text: "一" }, null, deliver);
  send("c", { text: "二" }, null, deliver);
  send("別的", { text: "三" }, null, deliver);
  await tick();
  calls[0]!.fail("連不上");
  await tick();
  expect(states("c")).toEqual([["一", "failed"], ["二", "failed"]]);
  expect(outgoing("c")[0]!.error).toBe("連不上");
  expect(states("別的")).toEqual([["三", "sending"]]);
  expect(unsentText("c")).toBe("一\n二");
  const { id } = calls[0]!.item;
  retry("c", id);
  await tick();
  expect(calls.at(-1)!.item.id).toBe(id);
  calls.at(-1)!.ok();
  await tick();
  expect(states("c")).toEqual([["二", "failed"]]);
});

test("已交給伺服器的不能取回；等著的取回後不會送出", async () => {
  const { calls, deliver } = wire();
  send("c", { text: "一" }, null, deliver);
  send("c", { text: "二", note: "main" }, null, deliver);
  await tick();
  const [a, b] = outgoing("c");
  expect(takeBack("c", a!.id, "c")).toBeNull();
  expect(takeBack("c", b!.id, "c")).toMatchObject({ text: "二", note: "main" });
  calls[0]!.ok();
  await tick();
  expect(calls).toHaveLength(1);
  expect(outgoing("c")).toEqual([]);
});

const item = (id: string, text: string, more: Partial<Outgoing> = {}): Outgoing => ({ id, text, state: "sending", error: null, queue: false, after: 5, known: [], skip: 0, note: "", ...more });
const user = (seq: number, text: string, from?: string) => ({ seq, kind: "user", text, ...(from === undefined ? {} : { from }) }) as ChatEvent;

test("伺服器的內容一則對一則：只算送出後才出現、由你送出的", () => {
  const two = [item("a", "好"), item("b", "好")];
  expect([...arrived(two, [user(5, "好")], [])]).toEqual([]);
  expect([...arrived(two, [user(6, "好", "main")], [])]).toEqual([]);
  expect([...arrived(two, [user(6, "好")], [])]).toEqual(["a"]);
  expect([...arrived(two, [user(6, "好")], [{ id: 1, text: "好" }])]).toEqual(["a", "b"]);
  expect([...arrived([item("a", "好", { known: [1] })], [], [{ id: 1, text: "好" }])]).toEqual([]);
  expect([...arrived([item("a", "好", { state: "failed" }), item("b", "好")], [user(6, "好")], [])]).toEqual(["b"]);
});

test("相同的文字連送兩次，第一則送到、第二則失敗：第二則不會當成已送到", async () => {
  const { calls, deliver } = wire();
  send("c", { text: "繼續", after: 5 }, null, deliver);
  send("c", { text: "繼續", after: 5 }, null, deliver);
  await tick();
  calls[0]!.ok();
  await tick();
  calls[1]!.fail("連不上");
  await tick();
  expect([...arrived(outgoing("c"), [user(6, "繼續")], [])]).toEqual([]);
  expect([...arrived(outgoing("c"), [user(6, "繼續"), user(7, "繼續")], [])]).toEqual([calls[1]!.item.id]);
});

test("以為失敗的其實送到了：移除；送出中的不動", async () => {
  const { calls, deliver } = wire();
  send("c", { text: "一" }, null, deliver);
  await tick();
  const ids = new Set([outgoing("c")[0]!.id]);
  settle("c", ids);
  expect(outgoing("c")).toHaveLength(1);
  calls[0]!.fail("x");
  await tick();
  settle("c", ids);
  expect(outgoing("c")).toEqual([]);
});

// 放最後：之後都算正在離開
test("重新整理中斷的送出：不放回草稿 (可能已送到)，後面還沒送的放回", async () => {
  const { calls, deliver } = wire();
  send("c", { text: "一" }, null, deliver);
  send("c", { text: "二" }, null, deliver);
  await tick();
  outgoingOnLeave();
  calls[0]!.fail("中斷");
  await tick();
  expect(outgoing("c").map((x) => x.state)).toEqual(["failed", "failed"]);
  expect(unsentText("c")).toBe("二");
});

test("貼上電腦上的路徑：core 換成 /workspace 之後仍認得是同一則", () => {
  const item = (text: string): Outgoing => ({ id: "x", text, state: "sent", error: null, queue: false, after: 5, known: [], skip: 0, note: "" });
  const got = (sent: string, stored: string) => arrived([item(sent)], [{ kind: "user", seq: 6, text: stored } as ChatEvent], []).has("x");
  expect(got("看 /Users/me/uran-workspace/main/a.ts:10 的逾時", "看 /workspace/main/a.ts:10 的逾時")).toBe(true);
  expect(got("/Users/me/uran-workspace/a.md 與 ~/uran-workspace/b.md", "/workspace/a.md 與 /workspace/b.md")).toBe(true);
  expect(got("/Users/me/my\\ files/a.md 與 /workspace/b.md", "/workspace/a.md 與 /workspace/b.md")).toBe(true);
  expect(got("file:///Users/me/uran-workspace/a%20b.md 好嗎", "/workspace/a b.md 好嗎")).toBe(true);
  expect(got("ls ~/uran-workspace", "ls /workspace")).toBe(true);
  // 不同的訊息
  expect(got("看 /Users/me/uran-workspace/main/a.ts", "看 /workspace/main/b.ts")).toBe(false);
  expect(got("看 /Users/me/uran-workspace/main/a.ts", "讀 /workspace/main/a.ts")).toBe(false);
  expect(got("看 a.ts", "看 /workspace/main/a.ts")).toBe(false);
  expect(got("/a\n/workspace/a.ts", "/workspace/a.ts")).toBe(false);
  expect(got("file:///%E0%A4%A", "/workspace/a.ts")).toBe(false);
});
