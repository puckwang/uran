// session 到期後在同一頁重新登入：到期時讀取失敗的內容重讀 (lib/useApi 訂閱)

const listeners = new Set<() => void>();

/** 重新登入後呼叫；回傳取消 */
export function onSignedBackIn(fn: () => void): () => void {
  listeners.add(fn);
  return () => {
    listeners.delete(fn);
  };
}

export function signedBackIn(): void {
  for (const l of [...listeners]) l();
}
