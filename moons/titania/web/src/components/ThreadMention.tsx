// 對話文字中提到的 Thread：圖示加標題的標籤，點了開啟該 Thread (規則見 lib/mentions.ts)

import { splitPaths, type FileRef, type PathPart } from "../lib/filePath";
import type { SlashCommand } from "../api/types";
import { splitMentions, type MentionPart, type Mentions, type MentionTarget } from "../lib/mentions";
import { slashParts, type SlashPart } from "../lib/slash";
import { FilePath } from "./FilePath";
import { Icon } from "./Icon";
import { Refd } from "./RefText";

/** 寫的是 id 時顯示標題 (沒有標題時照原文) */
export function ThreadMention({ text, target }: { text: string; target: MentionTarget }) {
  return (
    <a className="ch-mention" href={target.href} title={`開啟 Thread：${target.title || text}`}>
      <Icon name="org" size={12} />
      {target.title || text}
    </a>
  );
}

const NO_SKILLS: SlashCommand[] = [];

/** 純文字 (使用者的訊息)：提到的 Thread、Skill 與容器內的檔案路徑成為標籤，GitLab 參照成為連結 */
export function MentionText({ text, mentions, skills = NO_SKILLS }: { text: string; mentions: Mentions; skills?: readonly SlashCommand[] }) {
  const parts = slashParts(text, skills)
    .flatMap((p): (SlashPart | MentionPart)[] => (typeof p === "string" ? splitMentions(p, mentions) : [p]))
    .flatMap((p): (SlashPart | MentionPart | PathPart)[] => (typeof p === "string" ? splitPaths(p) : [p]));
  const files: FileRef[] = parts.flatMap((p) => (typeof p === "object" && "ref" in p ? [p.ref] : []));
  return <>{parts.map((p, i) => (typeof p === "string" ? <Refd key={i} text={p} /> : "skill" in p ? <span key={i} className="ch-mention ch-skill">{p.skill}</span> : "ref" in p ? <FilePath key={i} file={p.ref} all={files} /> : <ThreadMention key={i} text={p.text} target={p.target} />))}</>;
}
