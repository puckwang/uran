// 換頁後才顯示的成功訊息 (例如刪除後回到清單)：下一個頁面掛載時取出一次

import { useEffect } from "react";

let pending: string | null = null;

export function setFlash(msg: string) {
  pending = msg;
}

export function takeFlash(): string | null {
  const m = pending;
  pending = null;
  return m;
}

/** 頁面掛載時把留下的訊息交給 setNotice (toast) */
export function useFlash(setNotice: (msg: string) => void) {
  useEffect(() => {
    const m = takeFlash();
    if (m !== null) setNotice(m);
    // 只在掛載時取一次
  }, []);
}
