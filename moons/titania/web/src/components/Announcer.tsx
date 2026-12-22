import { useEffect } from "react";
import { announce, useAnnouncement } from "../lib/announce";
import { MessageBar } from "./ui";

/** 有連結的成功訊息顯示久一點，來得及按 */
const SHOW_MS = 10_000;

/** 離開後才完成的操作的結果 (lib/announce)；登出 (卸載) 時清除 */
export function Announcer() {
  const a = useAnnouncement();
  useEffect(() => {
    if (!a || a.error) return;
    const id = window.setTimeout(() => announce(null), SHOW_MS);
    return () => window.clearTimeout(id);
  }, [a]);
  useEffect(() => () => announce(null), []);
  return <MessageBar error={a?.error ?? null} notice={a?.notice} link={a?.link} onClose={() => announce(null)} />;
}
