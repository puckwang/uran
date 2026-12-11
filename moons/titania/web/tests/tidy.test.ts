import { describe, expect, it } from "vitest";
import { formatJson, formatMarkdown, formatText } from "../src/lib/tidy";

describe("JSON 格式整理", () => {
  it("2 個空白縮排、檔尾一個換行", () => {
    expect(formatJson('{"permissions":{"allow":["Read","Bash"]},"x":1}')).toEqual({
      text: '{\n  "permissions": {\n    "allow": [\n      "Read",\n      "Bash"\n    ]\n  },\n  "x": 1\n}\n',
    });
    expect(formatJson("{}")).toEqual({ text: "{}\n" });
  });
  it("不是 JSON：回錯誤", () => {
    expect("error" in formatJson('{"a":1,}')).toBe(true);
    expect("error" in formatJson("")).toBe(true);
  });
});

describe("Markdown 基本整理", () => {
  it("換行、行尾空白、連續空行、開頭與結尾的空行", () => {
    expect(formatMarkdown("\n\n# T\r\n\r\n\r\ntext  \t\n\n\n\nmore\n\n\n")).toBe("# T\n\ntext\n\nmore\n");
  });
  it("標題前後、清單與 code block 前補空行", () => {
    expect(formatMarkdown("intro\n## A\nbody\n- a\n- b\n  - c\ntext\n```sh\nx\n```")).toBe(
      "intro\n\n## A\n\nbody\n\n- a\n- b\n  - c\ntext\n\n```sh\nx\n```\n",
    );
    expect(formatMarkdown("para\n1. one\n2. two")).toBe("para\n\n1. one\n2. two\n");
  });
  it("硬換行保留兩個空白；最後一行與空行前的不保留", () => {
    expect(formatMarkdown("a   \nb  \n\nc  ")).toBe("a  \nb\n\nc\n");
  });
  it("fenced code block 內不動 (含空行、行尾空白、看起來像標題的行)", () => {
    const code = "````md\n# not heading  \n\n\n\n```\n- x\n````";
    expect(formatMarkdown(`text\n${code}\nafter`)).toBe(`text\n\n${code}\nafter\n`);
    // 沒有關閉的 fence：到檔尾都不動
    expect(formatMarkdown("~~~\na  \n\n\n")).toBe("~~~\na  \n");
  });
  it("不是清單或標題的寫法不動", () => {
    expect(formatMarkdown("---\nname: x\n---\n#tag\n-not list\n|a|b|")).toBe("---\nname: x\n---\n#tag\n-not list\n|a|b|\n");
  });
  it("冪等；空白內容為空字串", () => {
    const once = formatMarkdown("x\n# H\n- a\n\n\n```\n  y  \n```\n");
    expect(formatMarkdown(once)).toBe(once);
    expect(formatMarkdown(" \n\n")).toBe("");
  });
});

describe("依類型", () => {
  it("text 不整理", () => {
    expect(formatText("text", "a  \n\n\n")).toEqual({ text: "a  \n\n\n" });
    expect(formatText("markdown", "a  \n\n\n")).toEqual({ text: "a\n" });
  });
});
