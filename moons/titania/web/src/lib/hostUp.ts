// 主機重新連上的通知：HostsProvider 發出，useApi 重讀那一台上次讀取失敗的。獨立一個檔案：兩邊不互相匯入

const heard = new Set<(host: string) => void>();

export function onHostUp(cb: (host: string) => void): () => void {
  heard.add(cb);
  return () => void heard.delete(cb);
}

export const hostUp = (host: string): void => heard.forEach((cb) => cb(host));

/** 剛連上的主機 (第一次看到的不算：頁面正要讀) */
export function cameUp(was: ReadonlyMap<string, string>, now: readonly { name: string; state: string }[]): string[] {
  return now.filter((h) => h.state === "connected" && was.has(h.name) && was.get(h.name) !== "connected").map((h) => h.name);
}
