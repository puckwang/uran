/** core 的 Rust 原始碼去掉檔尾的測試模組；其他只給測試用的函式 (`#[cfg(test)]`) 之後仍是正式的程式 */
export function withoutTests(src: string): string {
  const at = src.lastIndexOf("\n#[cfg(test)]\nmod tests {");
  if (at < 0) throw new Error("找不到檔尾的測試模組");
  return src.slice(0, at);
}
