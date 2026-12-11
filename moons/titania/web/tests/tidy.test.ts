import { describe, expect, it } from "vitest";
import { formatJson, formatMarkdown, formatText } from "../src/lib/tidy";

describe("JSON 格式整理", () => {
  it("2 個空白縮排、檔尾一個換行", () => {
    expect(formatJson('{"permissions":{"allow":["Read","Bash"]},"x":1}')).toEqual({
      text: '{\n  "permissions": {\n    "allow": [\n      "Read",\n      "Bash"\n    ]\n  },\n  "x": 1\n}\n',
    });
    expect(formatJson("{}")).toEqual({ text: "{}\n" });
  });
  it("會改變內容時不整理：重複的 key、超過 2^53 的整數、位數太多的小數", () => {
    expect(formatJson('{"a":1,"b":{"x":1,"x":2}}')).toEqual({ error: 'key "x" 重複，整理格式會改變內容，不整理' });
    // 不同物件的同名 key 不算重複；跳脫後相同的 key 算重複
    expect(formatJson('{"a":{"x":1},"b":{"x":2}}')).toEqual({ text: '{\n  "a": {\n    "x": 1\n  },\n  "b": {\n    "x": 2\n  }\n}\n' });
    expect("error" in formatJson('{"x":1,"\\u0078":2}')).toBe(true);
    // 2^53 + 1 = 9007199254740993 無法精確表示 (變成 9007199254740992)
    expect(formatJson('{"id":9007199254740993}')).toEqual({ error: "數字 9007199254740993 無法精確表示，整理格式會改變內容，不整理" });
    expect("error" in formatJson("[0.12345678901234567890]")).toBe(true);
    // 2^53 = 9007199254740992 可以精確表示；寫法不同但值相同的不擋
    expect(formatJson("[9007199254740992, 1.0, 1e2, -0.5, 0, 1.5E-3]")).toEqual({ text: "[\n  9007199254740992,\n  1,\n  100,\n  -0.5,\n  0,\n  0.0015\n]\n" });
    // 字串裡的數字、跳脫的引號不影響
    expect(formatJson('{"s":"9007199254740993 \\" x","t":[true,false,null]}')).toEqual({ text: '{\n  "s": "9007199254740993 \\" x",\n  "t": [\n    true,\n    false,\n    null\n  ]\n}\n' });
  });
  it("-0 輸出會變成 0 (正負號不見)：不整理", () => {
    for (const z of ["-0", "-0.0", "-0e5", "-0E-3"]) expect(formatJson(`{"a":${z}}`)).toEqual({ error: `數字 ${z} 無法精確表示，整理格式會改變內容，不整理` });
    expect(formatJson('{"a":0,"b":-0.5,"c":"-0"}')).toEqual({ text: '{\n  "a": 0,\n  "b": -0.5,\n  "c": "-0"\n}\n' });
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
  it("清單內 (縮排 4 格) 的 fenced code block 也不動，前面不補空行", () => {
    const md = "- item\n\n    ```sh\n    a  \n\n\n    b\n    ```\n- next";
    expect(formatMarkdown(md)).toBe(`${md}\n`);
  });
  it("緊接在清單項目之後、縮排的 fence 前不補空行 (補了清單會變鬆散)；內容不動", () => {
    for (const md of ["1. x\n   ```\n   a  \n\n\n   ```", "- x\n  more\n  ```js\n  b  \n  ```", "- x\n\t```\n\tc  \n\t```"]) expect(formatMarkdown(md)).toBe(`${md}\n`);
    // 不縮排 (清單之後的新區塊)：照常補空行
    expect(formatMarkdown("- x\n```\ny\n```")).toBe("- x\n\n```\ny\n```\n");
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
