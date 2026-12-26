// 打開 Artifact 與專案網站的 Modal (components/ArtifactModal)：對話中的連結、Artifacts 頁與待辦共用。

import { createContext, useContext } from "react";
import type { ArtifactView } from "../api/types";
import { useFeatures } from "./features";
import { joinByTime, useJoined, type HostName, type OnHost, type Part } from "./hosts";

export type ArtifactTarget =
  /** chat：右邊的對話，沒有時是做出它的那段；version：沒有時跟著最新版 */
  | { host: HostName; chat: string | null; id: string; version: number | null; hash?: string }
  | { host: HostName; chat: string; site: string };

export const ArtifactOpener = createContext<((t: ArtifactTarget) => void) | null>(null);
/** 在哪段對話裡：點了連結，意見送給這一段 */
export const InChat = createContext<string | null>(null);

type Joined = { artifacts: OnHost<ArtifactView>[]; truncated: boolean };
const join = (parts: readonly Part<Joined>[]): Joined => ({
  artifacts: joinByTime<ArtifactView>((a) => a.updated_ms)(parts.map((p) => ({ host: p.host, data: p.data.artifacts }))),
  truncated: parts.some((p) => p.data.truncated),
});

/** 所有對話、所有主機的 Artifact (功能關閉時不讀) */
export const useArtifacts = () => useJoined<Joined>(useFeatures().on("artifacts") ? "/api/chats/artifacts?id=&artifact=" : null, join, { poll: true, keep: true });
/** 等你選的 */
export const waitingArtifacts = (l: Joined | null): OnHost<ArtifactView>[] => (l?.artifacts ?? []).filter((a) => a.waiting);
export const useOpenArtifact = () => useContext(ArtifactOpener);
