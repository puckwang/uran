// 對話文字中提到的 Thread：圖示加標題的標籤，點了開啟該 Thread (規則見 lib/mentions.ts)

import { splitMentions, type Mentions, type MentionTarget } from "../lib/mentions";
import { Icon } from "./Icon";

/** 寫的是 id 時顯示標題 (沒有標題時照原文) */
export function ThreadMention({ text, target }: { text: string; target: MentionTarget }) {
  return (
    <a className="ch-mention" href={target.href} title={`開啟 Thread：${target.title || text}`}>
      <Icon name="org" size={12} />
      {target.title || text}
    </a>
  );
}

/** 純文字 (使用者的訊息) */
export function MentionText({ text, mentions }: { text: string; mentions: Mentions }) {
  return <>{splitMentions(text, mentions).map((p, i) => (typeof p === "string" ? p : <ThreadMention key={i} text={p.text} target={p.target} />))}</>;
}
