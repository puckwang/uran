// 設定表單：各分頁的欄位、草稿 (字串或布林) 與目前值的轉換、修改的比對。
// 鍵與型別與 moons/titania/proto/src/settings.rs 的 SETTINGS 相同；能不能改 (writable) 以伺服器為準。

import type { ConfigChange, ConfigEntry, SettingValue } from "../api/types";
import { checkText, type Check } from "./validate";

export type FormSection = "general" | "agent" | "gitlab" | "auto" | "db" | "webui";

export type Kind = { t: "bool" } | { t: "int" } | { t: "text"; mono?: boolean } | { t: "choice"; options: readonly { value: string; label: string }[] } | { t: "list"; inherit?: boolean };

export interface Row {
  key: string;
  label: string;
  kind: Kind;
}

export interface Group {
  title: string;
  rows: Row[];
}

const BOOL: Kind = { t: "bool" };
const INT: Kind = { t: "int" };
const TEXT: Kind = { t: "text" };
const MONO: Kind = { t: "text", mono: true };
const LIST: Kind = { t: "list" };
/** 未設定時沿用 `gitlab.trusted_users` 的清單：清空 = 恢復未設定 (送 null) */
const INHERIT_LIST: Kind = { t: "list", inherit: true };
const choice = (...o: [string, string][]): Kind => ({ t: "choice", options: o.map(([value, label]) => ({ value, label })) });
const ASK_AUTO = choice(["ask", "詢問"], ["auto", "自動"]);

export const FORMS: Record<FormSection, Group[]> = {
  general: [
    {
      title: "容器",
      rows: [
        { key: "engine", label: "容器引擎", kind: choice(["auto", "auto"], ["podman", "podman"], ["docker", "docker"]) },
        { key: "workspace", label: "Workspace", kind: MONO },
      ],
    },
  ],
  agent: [
    {
      title: "資源",
      rows: [
        { key: "agent.memory", label: "記憶體", kind: MONO },
        { key: "agent.cpus", label: "CPU", kind: MONO },
      ],
    },
    {
      title: "Git",
      rows: [
        { key: "agent.git_user_name", label: "名稱", kind: TEXT },
        { key: "agent.git_user_email", label: "Email", kind: MONO },
      ],
    },
    {
      title: "建置",
      rows: [
        { key: "agent.image_max_age_days", label: "Image 過舊提醒 (天)", kind: INT },
        { key: "agent.npm_min_age_days", label: "npm 冷卻期 (天)", kind: INT },
        { key: "agent.apt_packages", label: "額外 Ubuntu 套件", kind: LIST },
        { key: "agent.telemetry", label: "Telemetry", kind: BOOL },
      ],
    },
  ],
  gitlab: [
    {
      title: "連線",
      rows: [
        { key: "gitlab.enabled", label: "啟用", kind: BOOL },
        { key: "gitlab.url", label: "網址", kind: MONO },
        { key: "gitlab.bot_username", label: "Bot 帳號", kind: MONO },
        { key: "gitlab.poll_interval", label: "輪詢間隔 (秒)", kind: INT },
      ],
    },
    {
      title: "範圍",
      rows: [
        { key: "gitlab.projects", label: "專案", kind: LIST },
        { key: "gitlab.groups", label: "群組", kind: LIST },
        { key: "gitlab.trusted_users", label: "信任的使用者", kind: LIST },
      ],
    },
    {
      title: "允許的動作",
      rows: [
        { key: "gitlab.allow.review_mr", label: "審查 MR", kind: BOOL },
        { key: "gitlab.allow.process_issue", label: "處理 Issue", kind: BOOL },
        { key: "gitlab.allow.comment", label: "留言", kind: BOOL },
        { key: "gitlab.allow.issue_update", label: "更新 Issue", kind: BOOL },
        { key: "gitlab.allow.clone", label: "Clone", kind: BOOL },
        { key: "gitlab.allow.push", label: "Push", kind: BOOL },
        { key: "gitlab.allow.create_mr", label: "建立 MR", kind: BOOL },
        { key: "gitlab.allow.approve", label: "Approve", kind: BOOL },
        { key: "gitlab.allow.mr_update", label: "更新 MR", kind: BOOL },
      ],
    },
    {
      title: "MR",
      rows: [
        { key: "gitlab.mr.label", label: "觸發 label", kind: MONO },
        { key: "gitlab.mr.allow_untrusted_creators", label: "接受不信任的建立者", kind: BOOL },
        { key: "gitlab.mr.max_changed_files", label: "變更檔案上限", kind: INT },
        { key: "gitlab.mr.large_mr", label: "超過上限時", kind: choice(["skip", "略過"], ["ask", "詢問"], ["review", "審查"]) },
        { key: "gitlab.mr.trusted_users", label: "信任的使用者", kind: INHERIT_LIST },
      ],
    },
    {
      title: "Issue",
      rows: [
        { key: "gitlab.issue.label", label: "觸發 label", kind: MONO },
        { key: "gitlab.issue.allow_untrusted_creators", label: "接受不信任的建立者", kind: BOOL },
        { key: "gitlab.issue.trusted_users", label: "信任的使用者", kind: INHERIT_LIST },
      ],
    },
    {
      title: "核准",
      rows: [
        { key: "gitlab.approval.push_ci", label: "Push 與 CI", kind: ASK_AUTO },
        { key: "gitlab.approval.approve", label: "Approve", kind: ASK_AUTO },
      ],
    },
    {
      title: "其他",
      rows: [
        { key: "gitlab.branch_prefix", label: "分支前綴", kind: MONO },
        { key: "gitlab.comment_visibility", label: "留言可見度", kind: choice(["internal", "內部"], ["public", "公開"]) },
        { key: "gitlab.repo_claude.keep", label: "保留的 Claude 設定", kind: LIST },
        { key: "gitlab.state_labels", label: "狀態 label", kind: BOOL },
      ],
    },
  ],
  auto: [
    {
      title: "Auto",
      rows: [
        { key: "auto.duration_minutes", label: "期間 (分鐘)", kind: INT },
        { key: "auto.max_agents", label: "同時執行的 Agent", kind: INT },
        { key: "auto.task_minutes", label: "每個任務上限 (分鐘)", kind: INT },
        { key: "auto.daily_limit", label: "每日任務上限", kind: INT },
      ],
    },
  ],
  db: [{ title: "資料庫", rows: [{ key: "db.enabled", label: "啟用", kind: BOOL }] }],
  webui: [
    {
      title: "WebUI",
      rows: [
        { key: "web.enabled", label: "啟用", kind: BOOL },
        { key: "web.port", label: "Port", kind: INT },
        { key: "web.user", label: "帳號", kind: MONO },
      ],
    },
  ],
};

/** 表單的草稿：開關為布林，其他為輸入框的文字 */
export type Draft = Record<string, string | boolean>;

/** 伺服器的值 → 草稿 (清單以 `, ` 連接；未設定為空字串) */
export function toDraft(kind: Kind, v: SettingValue | null | undefined): string | boolean {
  if (kind.t === "bool") return v === true;
  if (v === null || v === undefined) return "";
  if (Array.isArray(v)) return v.join(", ");
  return String(v);
}

export function draftOf(groups: Group[], entries: readonly ConfigEntry[]): Draft {
  const d: Draft = {};
  for (const r of rowsOf(groups)) d[r.key] = toDraft(r.kind, entries.find((e) => e.key === r.key)?.value);
  return d;
}

export function rowsOf(groups: Group[]): Row[] {
  return groups.flatMap((g) => g.rows);
}

/** 清單的輸入：以逗號或空白分隔，去掉空項 */
export function splitList(s: string): string[] {
  return s.split(/[,\s]+/u).filter((x) => x !== "");
}

const MAX_INT = 1_000_000_000;
const MAX_TEXT = 255;
const MAX_ITEMS = 100;

/** 草稿 → 送出的值；格式不對時回錯誤訊息 (伺服器仍會再檢查) */
export function toValue(kind: Kind, d: string | boolean): { value: SettingValue | null } | { error: string } {
  if (kind.t === "bool") return { value: d === true };
  const s = String(d);
  switch (kind.t) {
    case "int": {
      if (!/^[0-9]{1,10}$/.test(s) || Number(s) > MAX_INT) return { error: "需為 0 以上的整數" };
      return { value: Number(s) };
    }
    case "choice":
      return kind.options.some((o) => o.value === s) ? { value: s } : { error: "不在選項中" };
    case "list": {
      const items = splitList(s);
      if (kind.inherit && items.length === 0) return { value: null };
      if (items.length > MAX_ITEMS) return { error: `最多 ${MAX_ITEMS} 項` };
      for (const x of items) {
        const e = checkLength(x) ?? checkText(x, false);
        if (e) return { error: e };
      }
      return { value: items };
    }
    case "text": {
      // 清空 = 恢復預設值
      if (s === "") return { value: null };
      const e = checkLength(s) ?? checkText(s, false);
      return e ? { error: e } : { value: s };
    }
  }
}

function checkLength(s: string): Check {
  return Array.from(s).length > MAX_TEXT ? `不可超過 ${MAX_TEXT} 個字元` : null;
}

/** 比較用的正規化：清單忽略分隔方式 */
function same(kind: Kind, a: string | boolean, b: string | boolean): boolean {
  if (kind.t === "list") return splitList(String(a)).join(",") === splitList(String(b)).join(",");
  return a === b;
}

/** 有修改的列 (只看可寫的鍵) */
export function changedRows(groups: Group[], writable: (key: string) => boolean, base: Draft, draft: Draft): Row[] {
  return rowsOf(groups).filter((r) => writable(r.key) && r.key in draft && !same(r.kind, base[r.key] ?? "", draft[r.key]!));
}

/** 要送出的變更；有欄位不合格時回各欄位的錯誤 */
export function buildChanges(rows: Row[], draft: Draft): { changes: ConfigChange[] } | { errors: Record<string, string> } {
  const changes: ConfigChange[] = [];
  const errors: Record<string, string> = {};
  for (const r of rows) {
    const v = toValue(r.kind, draft[r.key] ?? "");
    if ("error" in v) errors[r.key] = v.error;
    else changes.push({ key: r.key, value: v.value });
  }
  return Object.keys(errors).length > 0 ? { errors } : { changes };
}

/** 網頁可寫入的 Secret (與 proto 的 SecretName 相同) */
export const SECRET_NAMES = ["anthropic-api-key", "claude-oauth-token", "github", "gitlab-bot-token"] as const;
export type SecretName = (typeof SECRET_NAMES)[number];

/** Secret 的值：1..=4095 個可見 ASCII (不含空白) */
export function checkSecret(s: string): Check {
  if (s.length < 1 || s.length > 4095) return "1 到 4095 個字元";
  return /^[\x21-\x7e]+$/.test(s) ? null : "只能用可見的 ASCII 字元 (不含空白)";
}
