// 同一個欄位兩邊都改過 (lib/serverDraft)：提示與儲存前的確認

import { Btn, Confirm, Txt } from "./ui";

/** 編輯期間內容在別處改過 (`what`：檔案或欄位)：草稿保留，由使用者決定儲存或讀入最新內容 */
export function StaleNote({ what, onReset }: { what: string; onReset: () => void }) {
  return (
    <span className="field-e" role="status">
      「{what}」在你編輯時已在別處改過；草稿保留，儲存會蓋掉那邊的修改。 <Btn onClick={onReset}>讀入最新內容</Btn>
    </span>
  );
}

/** 衝突的一個欄位：目前的值與你的值 */
export interface Clash {
  label: string;
  theirs: string;
  mine: string;
}

const value = (v: string) => (v.trim() === "" ? "(空白)" : v);

/** 儲存會蓋掉別處的修改：先逐欄列出兩邊的值；`rows` 為空時不顯示 */
export function ClashConfirm({ rows, onCancel, onConfirm }: { rows: readonly Clash[]; onCancel: () => void; onConfirm: () => void }) {
  return (
    <Confirm
      message={rows.length > 0 ? "你編輯時，這些欄位已在別處改過。儲存會蓋掉那邊的修改。" : null}
      title="蓋掉別處的修改"
      confirmLabel="蓋掉並儲存"
      danger
      facts={rows.map((r) => [
        r.label,
        <span className="clash">
          <span className="clash-k">目前的值</span>
          <Txt className="clash-v" value={value(r.theirs)} />
          <span className="clash-k">你的值</span>
          <Txt className="clash-v" value={value(r.mine)} />
        </span>,
      ])}
      onCancel={onCancel}
      onConfirm={onConfirm}
    />
  );
}
