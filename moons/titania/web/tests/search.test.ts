import { describe, expect, it } from "vitest";
import type { AgentView, ArtifactView, ChatView, EnvironmentView, FlowBrief, TaskView } from "../src/api/types";
import { href, parseRoute, samePage } from "../src/lib/router";
import { agentHits, artifactHits, chatHits, envHits, find, flowHits, score, serverWord, settingHits, suggested, taskHits, uniqueHits, type Hit } from "../src/lib/search";

const ID = "00000000-0000-4000-8000-000000000001";
const chat = (title: string, more: object = {}) => ({ id: ID, agent: "main", title, state: "idle", updated_ms: 0, ...more }) as unknown as ChatView;
const task = (id: number, title: string, more: object = {}) => ({ id, title, status: "queued", agent: null, ...more }) as unknown as TaskView;
const page = (title: string): Hit => ({ kind: "page", key: title, title, sub: "", route: { page: "tasks", id: null } });
const setting = (q: string) => find(settingHits(() => true, null), q, new Set(["setting"]))[0]?.hits ?? [];

describe("比對", () => {
  const h: Hit = { kind: "chat", key: "k", title: "修登入 Timeout 問題", sub: "main · 閒置", route: { page: "overview" }, more: "web.idle_minutes" };
  it("標題完全相同、開頭、含有、每個字、小字、說明，依序降低；不分大小寫", () => {
    expect(["修登入 timeout 問題", "修登入", "TIMEOUT", "問題 登入", "登入 main", "登入 idle_min"].map((q) => score(h, q))).toEqual([5, 4, 3, 2, 1, 0]);
  });
  it("少一個字就不算", () => expect(score(h, "登入 沒有")).toBeNull());
  it("#編號只找那一筆任務", () => {
    const hits = taskHits([task(12, "a"), task(120, "b 12"), task(3, "看 #12")]);
    expect(find(hits, " #12 ")[0]!.hits.map((x) => x.title)).toEqual(["a"]);
    expect(score(h, "#12")).toBeNull();
  });
  it("送給伺服器的字：最長的一個；#編號不送", () => {
    expect([serverWord("登入 timeout"), serverWord("#12"), serverWord("  ")]).toEqual(["timeout", "", ""]);
  });
});

it("Artifact：以名稱、檔名與做出它的對話找，等你選的標出；帶著編號，連結是清單", () => {
  const a = { id: ID, title: "匯出頁提案", name: "export.html", kind: "html", chat: ID, chat_title: "v0.3 衝刺", agent: "main", waiting: true, updated_ms: 0 } as unknown as ArtifactView;
  const [h] = artifactHits([{ ...a, host: "vm" }], 0);
  expect(["匯出", "html main", "export.html", "衝刺"].map((q) => score(h!, q))).toEqual([4, 1, 0, 0]);
  expect([h!.artifact, h!.host, h!.sub.startsWith("等你選 · HTML · main"), href(h!.route)]).toEqual([ID, "vm", true, "#/artifacts"]);
});

it("兩份任務清單合併：同一筆只留第一次的", () => {
  expect(uniqueHits(taskHits([task(2, "a"), task(1, "b"), task(2, "舊"), task(9, "c")])).map((h) => h.title)).toEqual(["a", "b", "c"]);
});

describe("分組", () => {
  it("最符合的那一組在前；同分照固定順序", () => {
    const hits = [...chatHits([chat("整理任務清單")], 0), page("任務")];
    expect(find(hits, "任務").map((g) => g.kind)).toEqual(["page", "chat"]);
    expect(find(hits, "務").map((g) => g.kind)).toEqual(["chat", "page"]);
    // 頁面是「開頭」、對話是「含有」：仍照固定順序
    expect(find(hits, "任").map((g) => g.kind)).toEqual(["chat", "page"]);
  });
  it("每種先列 5 筆，展開後全部；已封存的在同分的後面", () => {
    const hits = chatHits([chat("x 封存", { state: "closed" }), ...Array.from({ length: 6 }, (_, i) => chat(`x ${i}`))], 0);
    const g = find(hits, "x")[0]!;
    expect([g.hits.length, g.rest, g.hits[0]!.title]).toEqual([5, 2, "x 0"]);
    const full = find(hits, "x", new Set(["chat"]))[0]!;
    expect([full.hits.length, full.rest, full.hits[6]!.title]).toEqual([7, 0, "x 封存"]);
  });
  it("還沒打字：最近未封存的對話與各頁；沒有對話時只有頁面", () => {
    const chats = chatHits([chat("舊", { state: "closed" }), chat("新")], 0);
    expect(suggested(chats, [page("任務")]).map((g) => [g.label, g.hits.map((h) => h.title)])).toEqual([["最近的對話", ["新"]], ["頁面", ["任務"]]]);
    expect(suggested([], [page("任務")]).map((g) => g.kind)).toEqual(["page"]);
  });
});

describe("連結", () => {
  const on = (h: Hit[]) => h.map((x) => href(x.route));
  it("連到各自的頁，其他主機的帶主機", () => {
    expect(on(chatHits([chat("a"), { ...chat("b"), host: "vm" }], 0))).toEqual([`#/chats/${ID}`, `#/h/vm/chats/${ID}`]);
    expect(on(taskHits([task(7, "a"), { ...task(7, "b"), host: "vm" }]))).toEqual(["#/tasks?id=7", "#/h/vm/tasks?id=7"]);
    expect(on(agentHits([{ name: "main", environment: "default", configured: true }, { name: "gone", environment: "default", configured: false }] as AgentView[]))).toEqual(["#/agents/main"]);
    expect(on(flowHits([{ id: 3, name: "審查", steps: 2 } as FlowBrief]))).toEqual(["#/flows/3"]);
    expect(on(envHits([{ name: "default", agents: ["main"] } as unknown as EnvironmentView]))).toEqual(["#/environments/default"]);
  });
  it("任務的狀態看實際有沒有在執行", () => {
    expect(taskHits([task(7, "a", { status: "claimed" })], () => "idle")[0]!.sub).toBe("#7 · 閒置");
  });
});

describe("設定", () => {
  it("以名稱、鍵、說明都找得到，連到那一列", () => {
    for (const q of ["頂列的搜尋", "web.search", "Ctrl+K"]) expect(setting(q).map((h) => href(h.route))).toContain("#/settings/webui?key=web.search");
  });
  it("每一項的連結都解析得回來", () => {
    for (const h of settingHits(() => true, null)) {
      const { host: _, ...want } = h.route;
      expect(parseRoute(href(h.route))).toEqual(want);
    }
  });
  it("功能關著時不列它的設定", () => {
    const off = settingHits(() => false, null).map((h) => href(h.route));
    expect(off.filter((u) => /gitlab(-|\?|$)|github\?|lobby\.mentions/.test(u))).toEqual([]);
    expect(off).toContain("#/settings/features?key=gitlab.enabled");
  });
});

describe("#/settings/<分頁>?key=", () => {
  it("同一頁的另一項設定不算換頁 (修改中的留著)", () => {
    const at = (h: string) => parseRoute(h);
    expect(samePage(at("#/settings/webui"), at("#/settings/webui?key=web.search"))).toBe(true);
    expect(samePage(at("#/settings/webui"), at("#/settings/db?key=db.enabled"))).toBe(false);
    expect(samePage(at("#/settings/webui"), at("#/h/vm/settings/webui?key=web.search"))).toBe(false);
  });
  it("只收設定的鍵", () => {
    for (const bad of ["key=", "key=A", "key=a b", "key=../x", "key=%3Cimg%3E", "key=a.b&key=a.c", "x=1", "key=a..b"]) expect(parseRoute(`#/settings/webui?${bad}`)).toEqual({ page: "overview" });
  });
});
