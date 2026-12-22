import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiError, asKeyWarning, setCsrf } from "../src/api/client";
import { answerKeyWarning, keyWarningRows, NOT_SENT, sendText } from "../src/lib/keyWarning";

const C1 = "1".repeat(64);
const warning = (confirm: string) => ({ error: "the text looks like it contains a key; confirm to send it anyway", key_warning: { confirm, hits: [{ field: "body", line: 2, kind: "glpat-" }], total: 1 } });

/** 依序回應；`sent` 為每次送出的 body */
function answers(...list: [number, unknown][]) {
  const sent: unknown[] = [];
  vi.stubGlobal("fetch", async (_url: string, init: RequestInit) => {
    sent.push(JSON.parse(String(init.body)));
    const [status, body] = list.shift()!;
    return new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
  });
  return sent;
}

beforeEach(() => setCsrf("a".repeat(64)));
afterEach(() => vi.unstubAllGlobals());

const body = { action: "comment", body: "x\nglpat-example" };

describe("送到 GitLab 的文字含 key 形狀", () => {
  it("確認後以同一份內容加上 confirm 重送；沒有警告時不詢問", async () => {
    const sent = answers([409, warning(C1)], [200, { ok: true }], [200, { ok: true }]);
    const p = sendText("/api/gitlab/update", body);
    await vi.waitFor(() => {
      answerKeyWarning(true);
      expect(sent).toHaveLength(2);
    });
    expect(await p).toEqual({ ok: true });
    expect(sent).toEqual([body, { ...body, confirm: C1 }]);
    await sendText("/api/gitlab/update", body);
    // 確認不沿用到下一次
    expect(sent[2]).toEqual(body);
  });

  it("取消：不重送，以失敗回報 (呼叫端保留草稿)", async () => {
    const sent = answers([409, warning(C1)]);
    const p = sendText("/api/gitlab/update", body);
    const failed = expect(p).rejects.toThrow(NOT_SENT);
    const id = setInterval(() => answerKeyWarning(false), 1);
    await failed;
    clearInterval(id);
    expect(sent).toHaveLength(1);
  });

  it("其他錯誤 (含秘密) 直接失敗，不能確認", async () => {
    const sent = answers([409, { error: "the body contains a uran secret; remove it first" }]);
    const e = await sendText("/api/gitlab/update", body).catch((x: unknown) => x);
    expect(e).toBeInstanceOf(ApiError);
    expect((e as ApiError).keyWarning).toBeUndefined();
    expect(sent).toHaveLength(1);
  });

  it("警告的格式不符時當作沒有", () => {
    const w = warning(C1).key_warning;
    expect(asKeyWarning(w)).toEqual(w);
    for (const bad of [undefined, null, "x", { ...w, confirm: "短" }, { ...w, hits: [] }, { ...w, hits: [{ field: "body", kind: "x" }] }, { ...w, total: "1" }]) expect(asKeyWarning(bad)).toBeUndefined();
  });

  it("位置：欄位與行合併類別，超過列出的筆數時註明", () => {
    const hit = (field: string, line: number, kind: string) => ({ field, line, kind });
    expect(keyWarningRows({ confirm: C1, hits: [hit("title", 1, "ghp_"), hit("description", 3, "glpat-"), hit("description", 3, "AKIA")], total: 25 })).toEqual([
      ["標題第 1 行", "ghp_"],
      ["描述第 3 行", "glpat-、AKIA"],
      ["其他", "還有 22 處"],
    ]);
  });
});
