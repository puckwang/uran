// markdown-it 的粗體、斜體規則補上中日韓文字 (lib/markdown、lib/artifact)

import type MarkdownIt from "markdown-it";

const CJK = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Bopomofo}\u3001-\u303F\uFF01-\uFFEF]/u;
const CJK_PUNCT = /[\u3001-\u303F\uFF01-\uFF0F\uFF1A-\uFF20\uFF3B-\uFF40\uFF5B-\uFF65]/u;

/**
 * CommonMark 以空白與標點判斷 `**` 是開頭還是結尾，中日韓文字不以空白分詞，`**重點：**內容` 因此不會變粗體。
 * 與中日韓文字相鄰、或內側是全形標點時也算 (`*`、`~`；`_` 照 CommonMark)。
 */
export function fixCjk(m: InstanceType<typeof MarkdownIt>): InstanceType<typeof MarkdownIt> {
  m.inline.State = class extends m.inline.State {
    override scanDelims(start: number, canSplitWord: boolean) {
      const r = super.scanDelims(start, canSplitWord);
      if (!canSplitWord) return r;
      const prev = [...this.src.slice(Math.max(0, start - 2), start)].pop() ?? " ";
      const end = start + r.length;
      const next = end < this.posMax ? String.fromCodePoint(this.src.codePointAt(end)!) : " ";
      r.can_open ||= !/\s/.test(next) && (CJK.test(prev) || CJK_PUNCT.test(next));
      r.can_close ||= !/\s/.test(prev) && (CJK.test(next) || CJK_PUNCT.test(prev));
      return r;
    }
  };
  return m;
}
