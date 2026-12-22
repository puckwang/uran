import { useEffect } from "react";
import { answerKeyWarning, keyWarningRows, useKeyWarning } from "../lib/keyWarning";
import { Confirm, Txt } from "./ui";

/** 送到 GitLab 的文字含 key 形狀時的確認 (lib/keyWarning)；`page` 改變 (換頁) 或登出時視為取消 */
export function KeyWarningDialog({ page }: { page: unknown }) {
  const w = useKeyWarning();
  useEffect(() => () => answerKeyWarning(false), [page]);
  return (
    <Confirm
      message={w && "內容有像金鑰的字串，還沒有送出。"}
      title="內容像金鑰"
      confirmLabel="仍要送出"
      danger
      facts={w ? [...keyWarningRows(w).map(([at, kinds]) => [at, <Txt className="mono" value={kinds} />] as const), ["送出後", "看得到這個項目的人都能讀到；是真的金鑰就取消並移除"], ["稽核", "記下已確認與位置，不記內容"]] : []}
      onCancel={() => answerKeyWarning(false)}
      onConfirm={() => answerKeyWarning(true)}
    />
  );
}
