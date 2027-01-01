// 值旁邊的「編輯指引」「怎麼建立」：按了在這一列下方展開，留到收合為止

import { useState, type ReactNode } from "react";
import { PlainBtn } from "./ui";

/** `children` 展開後才掛載 */
export function Expand({ label, className, children }: { label: string; className?: string; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <PlainBtn className="linkbtn" aria-expanded={open} onClick={() => setOpen(!open)}>
        {open ? "收合" : label}
      </PlainBtn>
      {open && <div className={className ? `term ${className}` : "term"}>{children}</div>}
    </>
  );
}
