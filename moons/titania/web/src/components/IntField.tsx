// 整數的設定欄位 (總覽的齒輪、Agent 頁的指揮)

import { useState } from "react";
import { Tip } from "./ui";

/** 整數設定：輸入中保留文字，離開或 Enter 時才檢查；不合格時還原並以 ! 說明範圍 */
export function IntField({ label, value, min, max, onChange, hint, disabled, live, unit }: { label: string; value: number; min: number; max: number; onChange: (v: number) => void; hint?: string; /** 數字後面的單位 */ unit?: string; disabled?: boolean; /** 輸入中合格就套用 (在表單內：儲存鈕立即反映) */ live?: boolean }) {
  const [text, setText] = useState<string | null>(null);
  const [bad, setBad] = useState(false);
  const valid = (s: string) => s.trim() !== "" && Number.isInteger(Number(s)) && Number(s) >= min && Number(s) <= max;
  const commit = () => {
    // 沒改就離開：接受還原後的值
    if (text === null) return setBad(false);
    const v = Number(text);
    if (valid(text)) {
      setBad(false);
      if (v !== value) onChange(v);
    } else {
      setBad(true);
    }
    setText(null);
  };
  return (
    <label className="ov-opt">
      <span>{label}</span>
      <input
        className="inp"
        type="number"
        min={min}
        max={max}
        step={1}
        value={text ?? String(value)}
        disabled={disabled}
        aria-label={unit ? `${label} (${unit})` : label}
        aria-invalid={bad || undefined}
        onChange={(e) => {
          setBad(false);
          const s = e.currentTarget.value;
          setText(s);
          if (live && valid(s) && Number(s) !== value) onChange(Number(s));
        }}
        onBlur={commit}
        onKeyDown={(e) => {
          // 表單內：Enter 只套用這一欄，不連同尚未套用的值送出
          if (e.key !== "Enter") return;
          e.preventDefault();
          commit();
        }}
      />
      {unit && <span>{unit}</span>}
      {bad && <Tip text={`請輸入 ${min}–${max} 的整數`} />}
      {hint && <span className="dim ov-hint">{hint}</span>}
    </label>
  );
}
