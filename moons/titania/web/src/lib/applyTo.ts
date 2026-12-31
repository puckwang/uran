// 在 manager 填一次，寫進選的主機 (docs/hosts.md「Secret 與金鑰」)：值經 manager 送到那台，存在那台，讀不回來。

import { useMemo, useState } from "react";
import { ApiError } from "../api/client";
import type { FollowView, HostView } from "../api/types";
import { errorText } from "./coreText";
import { apiOn, useHost, useHosts, useLeader, type HostApi } from "./hosts";
import { clean } from "./text";

/** 要寫入的是哪一個；沒有 `kind` 的是設定頁的 Secret (各台不一定需要，不算缺少) */
export interface Item {
  kind?: NonNullable<FollowView["missing"]>[number]["kind"];
  environment?: string;
  name: string;
}

export interface Target {
  host: string;
  /** 那台還沒有值 */
  lacks: boolean;
  /** 那台沒有開啟加密 */
  plain: boolean;
  /** 連不上：不能選 */
  down: boolean;
}

const lacks = (f: FollowView, i: Item) => (f.missing ?? []).some((m) => m.kind === i.kind && m.name === i.name && (m.environment ?? "") === (i.environment ?? ""));

/** 可以套用的主機：設定跟著這台的。連不上的不知道有沒有跟著，照樣列出但不能選 */
export const targetsOf = (hosts: readonly HostView[], item: Item): Target[] =>
  hosts
    .filter((h) => h.state !== "connected" || h.follow)
    .map((h) => ({ host: h.name, lacks: !!h.follow && lacks(h.follow, item), plain: h.follow?.encrypted === false, down: h.state !== "connected" }));

/** 只有 manager 自己的頁面才有 */
export function useTargets(item: Item): Target[] {
  const [host, hosts, leader] = [useHost(), useHosts(), useLeader()];
  const { kind, environment, name } = item;
  return useMemo(() => (host !== null || leader !== null ? [] : targetsOf(hosts, { kind, environment, name })), [host, leader, hosts, kind, environment, name]);
}

/** 勾選的主機：預設不勾，秘密只送到選的。之後連不上的不送 */
export function usePicked(targets: readonly Target[]) {
  const [on, setOn] = useState<ReadonlySet<string>>(new Set());
  const hosts = targets.filter((t) => !t.down && on.has(t.host)).map((t) => t.host);
  const toggle = (h: string) =>
    setOn((s) => {
      const n = new Set(s);
      if (!n.delete(h)) n.add(h);
      return n;
    });
  return { hosts, toggle, clear: () => setOn(new Set()) };
}

const WAIT_MS = 20_000;
const STEP_MS = 1_500;

/** 新的名稱要等那台的設定跟上才能寫入；等不到時照樣送，由那台說明原因 */
async function arrive(api: HostApi, listed: (api: HostApi) => Promise<boolean>, waitMs: number, stepMs: number): Promise<void> {
  const until = Date.now() + waitMs;
  while (!(await listed(api).catch(() => false)) && Date.now() < until) await new Promise((r) => setTimeout(r, stepMs));
}

export interface Sent {
  ok: string[];
  failed: { host: string; why: string }[];
}

/** 只送現有的值時，由 manager 的 core 送出 (網頁讀不到值) */
export const copySecret = (api: HostApi, name: string, host: string) => api("/api/settings/secrets/copy", { method: "POST", body: { name, host } });

/** 同時寫進幾台，一台失敗不影響其他台 */
export async function sendTo(hosts: readonly string[], send: (api: HostApi, host: string) => Promise<unknown>, listed?: (api: HostApi) => Promise<boolean>, waitMs = WAIT_MS, stepMs = STEP_MS): Promise<Sent> {
  const out: Sent = { ok: [], failed: [] };
  await Promise.all(
    hosts.map(async (host) => {
      const api = apiOn(host);
      try {
        if (listed) await arrive(api, listed, waitMs, stepMs);
        await send(api, host);
        out.ok.push(host);
      } catch (e) {
        const why = e instanceof ApiError ? e.message : "請求失敗";
        out.failed.push({ host, why: clean(errorText(why) ?? why) });
      }
    }),
  );
  return out;
}

/** 存好後的訊息 (`saved` 為 null：只同步，manager 沒有改)；有失敗的主機時是錯誤 (manager 自己的已經存好) */
export function sentText(saved: string | null, s: Sent): { notice: string | null; error: string | null } {
  const synced = s.ok.length > 0 ? `同步至 ${s.ok.join("、")}` : "";
  const ok = saved === null ? synced && `已${synced}；在那台套用後才會生效` : synced ? `${saved}，並${synced}` : saved;
  if (s.failed.length === 0) return { notice: ok, error: null };
  return { notice: null, error: `${ok && `${ok}。`}沒有同步至 ${s.failed.map((f) => `${f.host}：${f.why}`).join("；")}` };
}
