import { afterEach, expect, it, vi } from "vitest";
import type { SlashCommand } from "../src/api/types";
import { addAttachments, attachments, beginSend, clearAttachments, fileName, MAX_FILE_BYTES, PART, removeAttachment, sendFailed, uploadAll } from "../src/lib/attachments";
import { base64 } from "../src/lib/base64";
import { chatDraft, clearChatDrafts, stashDrafts } from "../src/lib/chatDrafts";
import { commandChoices, permitState, splitFiles } from "../src/lib/chat";

const file = (name: string, size: number, type = "") => new File([new Uint8Array(size).map((_, i) => i % 251)], name, { type });
const calls: { agent?: string; name?: string; bytes?: number; id?: string; offset: number; data: string }[] = [];
let fail = false;
vi.mock("../src/api/client", () => ({
  api: async (_path: string, o: { body: (typeof calls)[number] }) => {
    if (fail) throw new Error("offline");
    calls.push(o.body);
    return { id: o.body.id ?? `id-${calls.length}`, done: true };
  },
}));
afterEach(() => {
  clearAttachments();
  calls.length = 0;
  fail = false;
});

it("檔名：路徑、看不見的字元換掉，太長時留副檔名，NFC", () => {
  expect(fileName("../../etc/passwd")).toBe(".._.._etc_passwd");
  expect(fileName("a\u202egnp.exe")).toBe("a_gnp.exe");
  expect(fileName("a\nb\\c\u200b.txt")).toBe("a_b_c_.txt");
  expect(fileName("e\u0301.txt")).toBe("\u00e9.txt");
  expect([fileName(""), fileName(" .. "), fileName(".")]).toEqual(["file", "file", "file"]);
  const long = fileName(`${"圖".repeat(100)}.png`);
  expect(new TextEncoder().encode(long).length).toBeLessThanOrEqual(200);
  expect(long.endsWith("圖.png")).toBe(true);
});

it("加入：空的、太大、超過 10 個的不收並說明，其他照常加入", () => {
  const big = { name: "big.zip", size: MAX_FILE_BYTES + 1, type: "" } as File;
  expect(addAttachments("c", [file("a", 1), file("空", 0), big])).toBe("空 是空的檔案或資料夾；big.zip 超過 20 MB，沒有加入");
  expect(attachments("c").map((a) => a.name)).toEqual(["a"]);
  expect(addAttachments("c", Array.from({ length: 12 }, (_, i) => file(`${i}`, 1)))).toContain("最多 10 個");
  expect(attachments("c")).toHaveLength(10);
  expect(attachments("other")).toEqual([]);
});

it("讀檔：加入時就讀，之後檔案讀不到也能送；讀不到的移除並說明，已移除的不說", async () => {
  const gone = (name: string, error: string) => {
    const f = file(name, 1);
    f.arrayBuffer = () => Promise.reject(new DOMException("", error));
    return f;
  };
  const live = file("a", 3);
  const told: string[] = [];
  const add = (chat: string, files: File[]) => addAttachments(chat, files, (why) => told.push(why));
  expect(add("c", [live, gone("b", "NotFoundError"), gone("d", "NotReadableError"), file("空", 0)])).toBe("空 是空的檔案或資料夾，沒有加入");
  // 加入後才被修改、搬走
  live.arrayBuffer = live.slice = () => {
    throw new DOMException("", "NotReadableError");
  };
  await vi.waitFor(() => expect(told).toHaveLength(1));
  expect(told[0]).toBe("空 是空的檔案或資料夾；讀不到 b：檔案已搬走、刪除，或是資料夾；讀不到 d：檔案剛被修改、是資料夾，或瀏覽器沒有權限 (NotReadableError)，沒有加入");
  expect(attachments("c").map((a) => a.name)).toEqual(["a"]);
  expect(await uploadAll("c", "main", new AbortController().signal)).toEqual(["id-1"]);
  expect(calls[0]).toMatchObject({ bytes: 3, data: base64(new Uint8Array([0, 1, 2])) });

  // 還沒讀完就送出：不送，也說得出原因
  add("e", [gone("b", "NotFoundError")]);
  await expect(uploadAll("e", "main", new AbortController().signal)).rejects.toThrow("讀不到 b：");
  expect(calls).toHaveLength(1);
  add("f", [gone("b", "NotFoundError")]);
  removeAttachment("f", attachments("f")[0]!.key);
  await new Promise((r) => setTimeout(r));
  expect(told).toHaveLength(2);
});

it("上傳：每段 512 KiB，合起來等於原檔；傳過的不重傳，換 Agent 時重傳", async () => {
  const f = file("a.bin", PART * 2 + 5);
  addAttachments("c", [f]);
  const signal = new AbortController().signal;
  expect(await uploadAll("c", "main", signal)).toEqual(["id-1"]);
  expect(calls.map((c) => [c.id, c.offset])).toEqual([[undefined, 0], ["id-1", PART], ["id-1", PART * 2]]);
  expect(calls[0]).toMatchObject({ agent: "main", name: "a.bin", bytes: f.size });
  const whole = calls.map((c) => atob(c.data)).join("");
  expect(whole === Array.from(new Uint8Array(await f.arrayBuffer()), (b) => String.fromCharCode(b)).join("")).toBe(true);
  expect(await uploadAll("c", "main", signal)).toEqual(["id-1"]);
  expect(calls).toHaveLength(3);
  expect(await uploadAll("c", "dev", signal)).toEqual(["id-4"]);
  fail = true;
  addAttachments("c", [file("b", 1)]);
  await expect(uploadAll("c", "dev", signal)).rejects.toThrow("offline");
  expect(attachments("c").map((a) => a.progress)).toEqual([null, null]);
});

it("送出：同一段對話一次只送一個；移除檔案時中止；失敗時只有檔案已不在才重傳", async () => {
  addAttachments("c", [file("a", 1)]);
  const run = beginSend("c")!;
  expect(beginSend("c")).toBeNull();
  expect(beginSend("other")).not.toBeNull();
  await uploadAll("c", "main", run.signal);
  sendFailed("c", new Error("5 messages are already waiting for this turn to end"));
  expect(attachments("c")[0]!.sent).not.toBeNull();
  sendFailed("c", new Error("an attached file is no longer there or belongs to another chat; attach it again"));
  expect(attachments("c")[0]!.sent).toBeNull();
  removeAttachment("c", attachments("c")[0]!.key);
  expect(run.signal.aborted).toBe(true);
  run.end();
  expect(beginSend("c")).not.toBeNull();
});

it("base64：分段轉換不影響結果 (長度跨過分段、需要 padding)", () => {
  expect(base64(new Uint8Array([251, 255, 0, 1]))).toBe("+/8AAQ==");
  const b = new Uint8Array(100_001).map((_, i) => (i * 7) % 256);
  expect(Uint8Array.from(atob(base64(b)), (c) => c.charCodeAt(0))).toEqual(b);
});

it("登出時清除；有附加的檔案時，重新載入前要先問", () => {
  expect(stashDrafts()).toBe(true);
  addAttachments("c", [file("a", 1)]);
  expect(stashDrafts()).toBe(false);
  clearChatDrafts();
  expect(attachments("c")).toEqual([]);
  expect(chatDraft("c")).toBe("");
});

const ID = "0f8fad5b-d9cb-469f-a165-70867728950e";
const block = (...lines: string[]) => `Attached files (from the user, read-only):\n${lines.join("\n")}`;
const png = `- /uploads/${ID}/螢幕 (1).png (image/png, 1024 bytes)`;

it("訊息後面的檔案：拆出來，不顯示路徑；排入後合併的也認得", () => {
  const f = { id: ID, name: "螢幕 (1).png", mime: "image/png", bytes: 1024 };
  expect(splitFiles(`看這張\n\n${block(png)}`)).toEqual({ text: "看這張", files: [f] });
  expect(splitFiles(block(png, `- /uploads/${ID}/a.txt (file, 5 bytes)`)).files.map((x) => x.mime)).toEqual(["image/png", "file"]);
  expect(splitFiles(`一\n\n${block(png)}\n\n二\n\n${block(png)}`)).toEqual({ text: "一\n\n二", files: [f, f] });
  expect(splitFiles(`${block(png)}\n\n二`)).toEqual({ text: "二", files: [f] });
  // 不是這個格式：原文照樣顯示
  for (const t of ["hi", block("- /uploads/../x (file, 1 bytes)"), block(`- /etc/${ID}/a (file, 1 bytes)`), `x ${block(png)}`]) expect(splitFiles(t)).toEqual({ text: t, files: [] });
});

it("/ 選單：開頭相同的在前；開始打參數後不列", () => {
  const all: SlashCommand[] = [{ name: "code-review" }, { name: "review" }, { name: "simplify" }];
  expect(commandChoices("/", all)).toHaveLength(3);
  expect(commandChoices("/Rev", all).map((c) => c.name)).toEqual(["review", "code-review"]);
  for (const t of ["", "review", "/review ", "/review x", "a /review"]) expect(commandChoices(t, all)).toEqual([]);
});

it("立即送出而中斷的詢問：不算拒絕或逾時", () => {
  const it0 = { kind: "permit" as const, seq: 1, tool: "Bash", input: "", truncated: false, allow: false, answeredMs: 1, reason: "interrupted by a message sent now" };
  expect(permitState(it0, true, 0, null)).toBe("void");
  expect(permitState({ ...it0, reason: "" }, true, 0, null)).toBe("denied");
});
