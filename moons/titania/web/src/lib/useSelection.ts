// 表格的勾選狀態；清單更新時自動移除已不存在的項目

import { useCallback, useMemo, useState } from "react";

export function useSelection<K>(keys: readonly K[]) {
  const [picked, setPicked] = useState<ReadonlySet<K>>(new Set());
  const selected = useMemo(() => new Set(keys.filter((k) => picked.has(k))), [keys, picked]);
  const toggle = useCallback((k: K) => {
    setPicked((p) => {
      const n = new Set(p);
      if (n.has(k)) n.delete(k);
      else n.add(k);
      return n;
    });
  }, []);
  const all = keys.length > 0 && selected.size === keys.length;
  const toggleAll = useCallback(() => setPicked(all ? new Set() : new Set(keys)), [all, keys]);
  const clear = useCallback(() => setPicked(new Set()), []);
  return { selected, toggle, toggleAll, all, clear };
}
