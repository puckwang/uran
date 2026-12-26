/** 這段對話的輸入框；Modal 與底下的頁面同時有時是 Modal 的 */
export function composerOf(chat: string): HTMLTextAreaElement | null {
  const at = `[data-composer="${CSS.escape(chat)}"] textarea`;
  return document.querySelector<HTMLTextAreaElement>(`dialog[open] ${at}`) ?? document.querySelector<HTMLTextAreaElement>(at);
}
