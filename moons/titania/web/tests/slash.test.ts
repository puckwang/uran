import { expect, it } from "vitest";
import type { SlashCommand } from "../src/api/types";
import { commandChoices, insertSlash, mayName, slashParts, typingSlash } from "../src/lib/slash";
import samples from "./fixtures/slash_mentions.json";

const names = (cs: SlashCommand[]) => cs.map((c) => c.name);

it("任何位置的 /名稱：與 core 的樣本一致", () => {
  const known = samples.known.map((name) => ({ name }));
  for (const c of samples.cases) {
    const parts = slashParts(c.text, known);
    expect(parts.flatMap((p) => (typeof p === "string" ? [] : [p.skill.slice(1)])), c.text).toEqual(c.names);
    // 原文不變
    expect(parts.map((p) => (typeof p === "string" ? p : p.skill)).join("")).toBe(c.text);
    if (c.names.length > 0) expect(mayName(c.text), c.text).toBe(true);
  }
});

it("只在開頭有效的不標", () => {
  const known = [{ name: "compact", start_only: true }];
  expect(slashParts("/compact", known)).toEqual([{ skill: "/compact" }]);
  expect(slashParts("先 /compact", known)).toEqual(["先 /compact"]);
  expect(slashParts("/compact，保留", known)).toEqual(["/compact，保留"]);
  expect(slashParts("/compact 保留 /review", [...known, { name: "review" }])).toEqual([{ skill: "/compact" }, " 保留 /review"]);
});

it("正在打的 /：句子中間、換行後與中文後面都列；路徑、網址、日期與程式碼不列", () => {
  const at = (s: string) => {
    const caret = s.indexOf("|");
    return typingSlash(s.replace("|", ""), caret);
  };
  expect(at("/|")).toEqual({ from: 0, word: "" });
  expect(at("改好後 /|")).toEqual({ from: 4, word: "" });
  expect(at("改好後\n/re|")).toEqual({ from: 4, word: "re" });
  expect(at("改好後/re|整理")).toEqual({ from: 3, word: "re" });
  expect(at("用 /re| 整理")).toEqual({ from: 2, word: "re" });
  expect(typingSlash("用/a和/re", 7, [{ name: "a" }])).toEqual({ from: 4, word: "re" });
  for (const no of ["和/|", "12/|", "2026/12/|", "https://|", "https://a.b/re|", "src/re|", "/etc/re|", "./re|", "`/re|", "```\n/re|", "/re|view", "/review |", "/|etc", "|/re", "docs/設計/re|"]) expect(at(no), no).toBeNull();
});

it("選了之後換掉正在打的字，游標在名稱與空格之後", () => {
  expect(insertSlash("用 /re 整理", 2, 5, "review")).toEqual({ text: "用 /review 整理", caret: 10 });
  expect(insertSlash("用/re整理", 1, 4, "review")).toEqual({ text: "用/review 整理", caret: 9 });
});

it("選單：開頭相同的在前；只在開頭有效的不列在其他位置", () => {
  const all: SlashCommand[] = [{ name: "code-review" }, { name: "compact", start_only: true }, { name: "review" }];
  expect(commandChoices("", true, all)).toHaveLength(3);
  expect(names(commandChoices("Rev", true, all))).toEqual(["review", "code-review"]);
  expect(names(commandChoices("co", false, all))).toEqual(["code-review"]);
  expect(names(commandChoices("rev", false, [...all, { name: "p:review" }]))).toEqual(["review", "p:review"]);
});
