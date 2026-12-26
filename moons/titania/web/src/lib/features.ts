// 可開關的功能 (docs/configuration.md「功能」)：關著時不顯示它的頁面與入口。開關是設定的鍵，在「設定 → 功能」。
// 讀到設定之前當作都關著，畫面不會先出現再消失；讀取失敗時當作都開著。

import { createContext, useContext } from "react";
import type { ConfigEntry } from "../api/types";
import type { Page, SettingsSection } from "./router";

export type Feature = "flows" | "schedules" | "lobby" | "artifacts" | "gitlab" | "github" | "db" | "remote";

/** 各功能的開關 (同 core 的設定；順序同「設定 → 功能」) */
export const FEATURE_KEYS: Readonly<Record<Feature, string>> = {
  flows: "flows.enabled",
  schedules: "schedules.enabled",
  lobby: "lobby.enabled",
  artifacts: "web.artifacts",
  gitlab: "gitlab.enabled",
  github: "github.enabled",
  db: "db.enabled",
  remote: "agent.remote_control",
};

/** 要先填好才能開的功能 (同 core 的檢查)：必填的設定、至少填一個的範圍，與填它們的頁 */
export const SETUP: Partial<Record<Feature, { keys: readonly string[]; scope: readonly string[]; section: SettingsSection }>> = {
  gitlab: { keys: ["gitlab.url", "gitlab.bot_username"], scope: ["gitlab.projects", "gitlab.groups"], section: "gitlab" },
  github: { keys: ["github.app_id"], scope: ["github.repos", "github.owners"], section: "github" },
};

/** 屬於某個功能的頁面 */
export const PAGE_FEATURE: Partial<Record<Page, Feature>> = { flows: "flows", schedules: "schedules", lobby: "lobby", artifacts: "artifacts", gitlab: "gitlab" };

/** 屬於某個功能的設定頁 */
export const SECTION_FEATURE: Partial<Record<SettingsSection, Feature>> = { queue: "gitlab", gitlab: "gitlab", "gitlab-mr": "gitlab", "gitlab-push": "gitlab", github: "github", db: "db" };

/** 各功能專用的 Secret */
export const SECRET_FEATURE: Readonly<Record<string, Feature>> = { "gitlab-bot-token": "gitlab", "github-app-key": "github" };

export interface FeatureState {
  /** 已經讀到設定 */
  ready: boolean;
  /** 讀不到設定的原因 */
  error: string | null;
  on: (f: Feature) => boolean;
  /** 預設開啟的開關 (設定的鍵) 被關掉了；還沒讀到、讀不到或舊版沒有這個鍵時為否 */
  off: (key: string) => boolean;
  /** 開著，或可以開 (`canTurnOn`) */
  setUp: (f: Feature) => boolean;
  reload: () => void;
}

type Value = (key: string) => ConfigEntry["value"] | undefined;

/** 開著，或開之前要填的都填了 (沒填的 App ID 是 0) */
export function canTurnOn(f: Feature, value: Value): boolean {
  const need = SETUP[f];
  if (need === undefined || value(FEATURE_KEYS[f]) === true) return true;
  const filled = (k: string) => {
    const v = value(k);
    return Array.isArray(v) ? v.length > 0 : ![undefined, null, "", 0].includes(v as never);
  };
  return need.keys.every(filled) && need.scope.some(filled);
}

export function featureState(entries: readonly ConfigEntry[] | null, error: string | null = null, reload: () => void = () => undefined): FeatureState {
  const value: Value = (key) => entries?.find((e) => e.key === key)?.value;
  // 讀不到設定：不知道開著沒有，都列出來 (關著的由 core 拒絕)，不讓在用的功能默默消失
  const unknown = entries === null && error !== null;
  const on = (f: Feature) => unknown || value(FEATURE_KEYS[f]) === true;
  return { ready: entries !== null, error, on, off: (key) => value(key) === false, setUp: (f) => unknown || (entries !== null && canTurnOn(f, value)), reload };
}

export const Features = createContext<FeatureState>(featureState(null));

export const useFeatures = (): FeatureState => useContext(Features);

/** 設定選單要不要列出這一頁：功能開著，或正在看它 (由「設定 → 功能」連過來設定) */
export function sectionShown(section: SettingsSection, current: string, on: (f: Feature) => boolean): boolean {
  const f = SECTION_FEATURE[section];
  return f === undefined || on(f) || section === current;
}
