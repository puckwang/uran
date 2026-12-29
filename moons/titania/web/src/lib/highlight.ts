// 檔案檢視的語法上色 (docs/web/chats.md「檔案」)：highlight.js 的結果取成一段一段的文字與類別，由 React 產生元素，不經過 HTML 字串。

import hljs from "highlight.js/lib/core";
import type { Emitter } from "highlight.js";
import bash from "highlight.js/lib/languages/bash";
import c from "highlight.js/lib/languages/c";
import cpp from "highlight.js/lib/languages/cpp";
import csharp from "highlight.js/lib/languages/csharp";
import css from "highlight.js/lib/languages/css";
import diff from "highlight.js/lib/languages/diff";
import dockerfile from "highlight.js/lib/languages/dockerfile";
import go from "highlight.js/lib/languages/go";
import graphql from "highlight.js/lib/languages/graphql";
import ini from "highlight.js/lib/languages/ini";
import java from "highlight.js/lib/languages/java";
import javascript from "highlight.js/lib/languages/javascript";
import json from "highlight.js/lib/languages/json";
import kotlin from "highlight.js/lib/languages/kotlin";
import less from "highlight.js/lib/languages/less";
import lua from "highlight.js/lib/languages/lua";
import makefile from "highlight.js/lib/languages/makefile";
import markdown from "highlight.js/lib/languages/markdown";
import php from "highlight.js/lib/languages/php";
import powershell from "highlight.js/lib/languages/powershell";
import protobuf from "highlight.js/lib/languages/protobuf";
import python from "highlight.js/lib/languages/python";
import ruby from "highlight.js/lib/languages/ruby";
import rust from "highlight.js/lib/languages/rust";
import scss from "highlight.js/lib/languages/scss";
import sql from "highlight.js/lib/languages/sql";
import swift from "highlight.js/lib/languages/swift";
import typescript from "highlight.js/lib/languages/typescript";
import xml from "highlight.js/lib/languages/xml";
import yaml from "highlight.js/lib/languages/yaml";

const LANGUAGES = { bash, c, cpp, csharp, css, diff, dockerfile, go, graphql, ini, java, javascript, json, kotlin, less, lua, makefile, markdown, php, powershell, protobuf, python, ruby, rust, scss, sql, swift, typescript, xml, yaml };
type Language = keyof typeof LANGUAGES;

/** 副檔名與檔名 → 語言；語言自己的名稱與別名 (`ts`、`py`、`sh`) 由 highlight.js 認得 */
const ALSO: Record<string, Language> = {
  cts: "typescript", mts: "typescript", jsonc: "json", json5: "json", jsonl: "json", vue: "xml", svelte: "xml", razor: "xml", cshtml: "xml", csproj: "xml",
  mdx: "markdown", cfg: "ini", conf: "ini", lock: "ini", tf: "ini", gradle: "java", containerfile: "dockerfile", graphql: "graphql",
};

/** 太大的不上色：整段一次算完會卡住畫面 */
const MAX = 200_000;

export interface Token {
  /** 樣式的類別 (`hl-…`)；空字串為一般文字 */
  cls: string;
  text: string;
}

const CLASS: Record<string, string> = {
  keyword: "k", literal: "k", operator: "", string: "s", regexp: "s", char: "s", "meta string": "s", comment: "c", doctag: "c", quote: "c", number: "n", symbol: "n",
  built_in: "t", type: "t", "title.class": "t", "title.class.inherited": "t", attr: "n", attribute: "n", property: "n", variable: "t", "variable.language": "k", "template-variable": "t",
  title: "f", "title.function": "f", "title.function.invoke": "f", section: "f", name: "k", tag: "", meta: "c", "selector-tag": "k", "selector-class": "f", "selector-id": "f", "selector-attr": "n", "selector-pseudo": "n",
  addition: "add", deletion: "del", link: "s", bullet: "k", code: "s", strong: "b", emphasis: "i", subst: "",
};

class Tokens implements Emitter {
  readonly list: Token[] = [];
  private readonly scopes: string[] = [];
  startScope(name: string) {
    // 不認得的照外層
    this.scopes.push(CLASS[name] ?? this.scopes.at(-1) ?? "");
  }
  endScope() {
    this.scopes.pop();
  }
  // highlight.js 的舊名稱
  openNode(name: string) {
    this.startScope(name);
  }
  closeNode() {
    this.endScope();
  }
  addText(text: string) {
    if (text === "") return;
    const cls = this.scopes.at(-1) ?? "";
    const last = this.list.at(-1);
    if (last && last.cls === cls) last.text += text;
    else this.list.push({ cls, text });
  }
  __addSublanguage(other: Emitter) {
    for (const t of (other as Tokens).list) this.list.push({ ...t });
  }
  toHTML() {
    return "";
  }
  finalize() {}
}

for (const [name, define] of Object.entries(LANGUAGES)) hljs.registerLanguage(name, define);
hljs.configure({ __emitter: Tokens });

/** 檔名或 markdown 程式碼區塊的語言名稱 → 語言；不認得時為 null */
export function languageOf(name: string): string | null {
  const base = (name.split("/").pop() ?? "").toLowerCase();
  const ext = base.includes(".") ? base.slice(base.lastIndexOf(".") + 1) : base;
  if (!/^[a-z0-9+#_-]{1,20}$/.test(ext)) return null;
  return Object.hasOwn(ALSO, ext) ? ALSO[ext]! : hljs.getLanguage(ext) ? ext : null;
}

/** 依序接起來等於原文；不認得的語言、太大或失敗時是一整段 */
export function highlight(text: string, language: string | null): Token[] {
  const plain = [{ cls: "", text }];
  if (language === null || text.length > MAX) return plain;
  try {
    const list = (hljs.highlight(text, { language, ignoreIllegals: true })._emitter as Tokens).list;
    return list.reduce((n, t) => n + t.text.length, 0) === text.length ? list : plain;
  } catch {
    return plain;
  }
}
