// 頁面的篩選寫進網址：重新整理或分享連結後還在

import { useState } from "react";

/**
 * `from`：這次的網址解析出的物件 (每次 hashchange 都是新的)；換了就以網址的篩選 `init` 為準 (導覽、上一頁)。
 * 改篩選時取代目前的網址 (不加入上一頁的紀錄、不觸發換頁)。只在使用者改篩選時寫：effect 寫的話，可能蓋掉剛換掉、還沒觸發 hashchange 的網址。
 * `link` 回傳 null 時不寫
 */
export function useUrlFilter<F extends object>(from: object | undefined, init: F, link: (f: F) => string | null): [F, (patch: Partial<F>) => void] {
  const [state, setState] = useState({ from, f: init });
  const moved = state.from !== from;
  if (moved) setState({ from, f: init });
  const f = moved ? init : state.f;
  const set = (patch: Partial<F>) => {
    const next = { ...f, ...patch };
    setState({ from, f: next });
    const h = link(next);
    if (h !== null && window.location.hash !== h) window.history.replaceState(window.history.state, "", h);
  };
  return [f, set];
}
