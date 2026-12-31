import { describe, expect, it } from "vitest";
import type { LobbyMessage, LobbySeat, LobbyTopic } from "../src/api/types";
import { errorText, noticeText, toolLabel } from "../src/lib/coreText";
import { ALL, allOf, insertMention, isLong, onlyAgent, quote, QUOTE_MAX, recipients, saidParts, seatLabel, seatShown, topicOrder, topicWaits, toEveryone, typingMention } from "../src/lib/lobby";
import { noticeTo } from "../src/lib/notify";
import { href, parseRoute, samePage } from "../src/lib/router";
import { riskOf } from "../src/lib/settings";

const agents = ["dev", "dev-2", "reviewer"];
const seat = (x: Partial<LobbySeat> = {}): LobbySeat => ({ agent: "dev", chat: "c", state: "idle", done: 0, total: 0, ...x });
const msg = (id: number, agent?: string): LobbyMessage => ({ id, ...(agent ? { agent } : {}), text: "x", to: [], created_ms: 0 });
const topic = (id: number, messages: LobbyMessage[], seats: LobbySeat[] = []): LobbyTopic => ({ id, updated_ms: 0, messages, skipped: 0, seats });

describe("要給誰", () => {
  it("只認從選單選過、還留在文字裡的", () => {
    expect(recipients("@dev 看一下", ["dev"], agents)).toEqual(["dev"]);
    // 自己打的、貼上的不算
    expect(recipients("log：@reviewer failed", [], agents)).toEqual([]);
    expect(recipients("@dev log：@reviewer failed", ["dev"], agents)).toEqual(["dev"]);
    // 選了又刪掉
    expect(recipients("看一下", ["dev"], agents)).toEqual([]);
    expect(recipients("請@dev看", ["dev"], agents)).toEqual(["dev"]);
  });

  it("名稱要完整：不會認成別的 Agent、email 或路徑", () => {
    expect(recipients("@dev-2 看一下", ["dev"], agents)).toEqual([]);
    expect(recipients("@dev-2 看一下", ["dev", "dev-2"], agents)).toEqual(["dev-2"]);
    for (const t of ["a@dev", "x.@dev", "/@dev", "@@dev", "@dev_1", "@device", "＠dev", "@Dev"]) expect(recipients(t, ["dev"], agents), t).toEqual([]);
  });

  it("所有 Agent；已經不存在的不送", () => {
    expect(recipients(`@${ALL} 各提一個`, [ALL], agents)).toEqual(agents);
    expect(recipients(`@${ALL} 各提一個`, [], agents)).toEqual([]);
    expect(recipients("@gone 看", ["gone"], agents)).toEqual([]);
  });

  it("其他主機的 Agent：`@vm` 與 `@vm:dev` 分得開，接著的文字不是 Agent 時照舊", () => {
    const all = ["dev", "vm", "vm:dev", "vm:main"];
    expect(recipients("@vm:dev 看", ["vm", "vm:dev"], all)).toEqual(["vm:dev"]);
    expect(recipients("@dev:看一下", ["dev"], all)).toEqual(["dev"]);
    expect(recipients("@vm:foo", ["vm"], all)).toEqual(["vm"]);
    expect(recipients(`@${allOf("vm")} 各提一個`, [allOf("vm")], all)).toEqual(["vm:dev", "vm:main"]);
    expect(recipients(`@${ALL} 各提一個`, [ALL], all)).toEqual(["dev", "vm"]);
    // 只寫了那一台的，不會變成這台電腦的
    expect(recipients(`@${allOf("vm")}`, [ALL], all)).toEqual([]);
    expect(toEveryone(`@${allOf("vm")}`, [allOf("vm")], all)).toBe(true);
    expect(toEveryone("@vm:dev", ["vm:dev"], all)).toBe(false);
    expect(typingMention("@vm：De", 6)).toEqual({ from: 0, query: "vm:de" });
    expect(insertMention("@vm：De", 0, 6, "vm:dev").text).toBe("@vm:dev ");
    expect(saidParts("給 @vm:dev 與 @dev:x", ["dev", "vm:dev"])).toEqual(["給 ", { agent: "vm:dev" }, " 與 ", { agent: "dev" }, ":x"]);
    expect(saidParts(`@${allOf("vm")} 好`, ["vm:dev", "vm:main"])).toEqual([{ agent: allOf("vm") }, " 好"]);
    expect(seatLabel(seat({ offline: true, state: "gone" })).text).toBe("等主機連上");
  });

  it("話題裡只有一個 Agent 時可以省略", () => {
    expect(recipients("再改一下", [], agents, "dev")).toEqual(["dev"]);
    expect(recipients("@reviewer 看", ["reviewer"], agents, "dev")).toEqual(["reviewer"]);
    expect(recipients("再改一下", [], agents, "gone")).toEqual([]);
    expect(onlyAgent({ seats: [seat(), seat({ chat: "d" })] })).toBe("dev");
    expect(onlyAgent({ seats: [seat(), seat({ agent: "reviewer" })] })).toBeNull();
    expect(onlyAgent({ seats: [] })).toBeNull();
  });
});

describe("網址", () => {
  it("過程在其他主機", () => {
    const id = "50000000-0000-4000-8000-000000000001";
    const r = { page: "lobby" as const, side: `vm/${id}` };
    expect(href(r)).toBe(`#/lobby?side=vm/${id}`);
    expect(parseRoute(href(r))).toEqual(r);
    expect(parseRoute(`#/lobby?side=../${id}`)).toEqual({ page: "lobby" });
  });
});

describe("輸入 @", () => {
  it("游標前的 @", () => {
    expect(typingMention("@", 1)).toEqual({ from: 0, query: "" });
    expect(typingMention("請@De 看", 4)).toEqual({ from: 1, query: "de" });
    expect(typingMention("@dev 看", 5)).toBeNull();
    expect(typingMention("a@dev", 5)).toBeNull();
    expect(typingMention("x\n@r", 4)).toEqual({ from: 2, query: "r" });
  });
  it("插入後游標在名稱之後", () => {
    expect(insertMention("@d", 0, 2, "dev")).toEqual({ text: "@dev ", caret: 5 });
    expect(insertMention("請 @d 看", 2, 4, "dev")).toEqual({ text: "請 @dev 看", caret: 7 });
    expect(insertMention("@d\n看", 0, 2, "dev")).toEqual({ text: "@dev \n看", caret: 5 });
    expect(insertMention("請@看", 1, 2, "dev")).toEqual({ text: "請@dev 看", caret: 6 });
  });
});

describe("顯示", () => {
  it("只有真的 @ 到的成為標籤；接起來等於原文", () => {
    const text = "@dev @dev-2 a@dev @reviewer";
    const parts = saidParts(text, ["dev", "dev-2"]);
    expect(parts).toEqual([{ agent: "dev" }, " ", { agent: "dev-2" }, " a@dev @reviewer"]);
    expect(parts.map((p) => (typeof p === "string" ? p : `@${p.agent}`)).join("")).toBe(text);
    // 名稱不合格時不當成正規表示式
    expect(saidParts("@x", [".*", "(("])).toEqual(["@x"]);
  });
  it("太長的先收合", () => {
    expect(isLong("a\n".repeat(10))).toBe(false);
    expect(isLong("a\n".repeat(11))).toBe(true);
    expect(isLong("字".repeat(901))).toBe(true);
  });
  it("引用帶上內容，最多 2000 字", () => {
    expect(quote({ agent: "dev", text: "一\n\n二" }, "接著")).toBe("> dev：一\n>\n> 二\n\n接著");
    expect(quote({ agent: "dev", text: "字".repeat(QUOTE_MAX + 5) }, "")).toBe(`> dev：${"字".repeat(QUOTE_MAX)}…\n\n`);
  });
  it("話題依你最後說話的先後，Agent 回覆不會換位置", () => {
    const a = topic(1, [msg(1), msg(9, "dev")]);
    const b = topic(2, [msg(2), msg(3, "dev")]);
    expect(topicOrder([a, b]).map((t) => t.id)).toEqual([1, 2]);
    expect(topicOrder([topic(1, [msg(1), msg(10)]), b]).map((t) => t.id)).toEqual([2, 1]);
  });
  it("等你處理與狀態", () => {
    expect(topicWaits(topic(1, [], [seat({ approval: true })]))).toBe(true);
    expect(topicWaits({ seats: [], held: [{ message: 1, count: 1 }] })).toBe(true);
    expect(topicWaits(topic(1, [], [seat({ state: "running" })]))).toBe(false);
    expect(seatShown(seat())).toBe(false);
    expect(seatShown(seat({ error: "timed out after 30 minutes" }))).toBe(true);
    expect(seatLabel(seat({ state: "queued" })).text).toBe("排隊中");
    expect(seatLabel(seat({ approval: true })).text).toBe("等你核准");
    expect(seatLabel(seat({ state: "gone" })).text).toBe("不能再接著說");
  });
});

describe("路由、文字、設定", () => {
  const id = "0f8fad5b-d9cb-469f-a165-70867728950e";
  it("路由", () => {
    for (const h of ["#/lobby", "#/lobby/archived", `#/lobby?side=${id}`, `#/lobby/archived?side=${id}`]) expect(href(parseRoute(h))).toBe(h);
    for (const q of ["side=x", `side=${id.toUpperCase()}`, `side=${id}&x=1`, "side=approvals"]) expect(parseRoute(`#/lobby?${q}`), q).toEqual({ page: "lobby" });
    expect(parseRoute("#/lobby/x")).toEqual({ page: "overview" });
    expect(samePage(parseRoute("#/lobby"), parseRoute(`#/lobby?side=${id}`))).toBe(true);
  });
  it("core 的文字", () => {
    expect(errorText("this feature is off (lobby.enabled = false); the user can turn it on in the WebUI under Settings > Features, or with `uran config set lobby.enabled true --yes`")).toBe("大廳沒有開啟：到「設定 → 功能」開啟");
    expect(errorText("topic 9 does not exist")).toContain("已不存在");
    const text = "lobby topic 3: the agents used all of their mentions and wait for you to continue";
    expect(noticeText(text, "lobby")).toContain("繼續");
    expect(noticeTo({ kind: "lobby", text, agent: "dev", chat: id })).toBe("#/lobby");
    expect([toolLabel("mcp__uran__read_topic"), toolLabel("mention_agent")]).toEqual(["讀取話題", "@ 別的 Agent"]);
  });
  it("開啟與調高時說明後果", () => {
    expect(riskOf("lobby.enabled", true)).not.toBeNull();
    expect(riskOf("lobby.enabled", false)).toBeNull();
    expect(riskOf("lobby.mentions", "7")).not.toBeNull();
    expect(riskOf("lobby.mentions", "6")).toBeNull();
  });
});
