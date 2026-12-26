// 對話中的 Artifact (docs/web/artifacts.md)：文字裡的連結，與 show_artifact、show_site 的卡片。點了打開 Modal

import { useContext, type ReactNode } from "react";
import { problemText, type ArtifactLink } from "../lib/artifact";
import type { Shown } from "../lib/chat";
import { useHost } from "../lib/hosts";
import { ArtifactOpener, InChat } from "../lib/openArtifact";
import { Icon } from "./Icon";

/** 文字裡的連結；打不開的顯示成一般文字 */
export function ArtifactChip({ to, children }: { to: ArtifactLink; children?: ReactNode }) {
  const open = useContext(ArtifactOpener);
  const chat = useContext(InChat);
  const host = useHost();
  if ("problem" in to) {
    return (
      <span className="fp-gone" title={problemText(to.problem)}>
        {children}
      </span>
    );
  }
  if (open === null) return <>{children}</>;
  return (
    <button type="button" className="fp-open ar-chip" onClick={() => open({ host, chat, ...to })}>
      <Icon name="doc" size={13} />
      <span>{children}</span>
    </button>
  );
}

export function ShownCard({ shown }: { shown: Shown }) {
  const open = useContext(ArtifactOpener);
  const chat = useContext(InChat);
  const host = useHost();
  if (open === null || chat === null) return null;
  const site = shown.kind === "site";
  return (
    <button type="button" className="ar-card" onClick={() => open(site ? { host, chat, site: shown.site } : { host, chat, id: shown.id, version: shown.version })}>
      <Icon name={site ? "globe" : "doc"} size={16} />
      <span className="ar-card-t">{site ? `localhost:${shown.site}` : shown.title}</span>
      <span className="dim">{site ? "專案網站" : shown.version === 1 ? "Artifact" : `Artifact 第 ${shown.version} 版`}</span>
      <span className="ar-card-o">開啟</span>
    </button>
  );
}
