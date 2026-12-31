import { describe, expect, it } from "vitest";
import routes from "../../src/routes.rs?raw";

// titania 只要有一個 topic 不收，就拒絕整條連線，所有分頁都收不到即時更新。
// 所以每個自動更新的 API 都要在 titania 的 `Route::streamable` 內。

const names = new Set(/fn streamable\(self\)[\s\S]*?matches!\(([\s\S]*?)\n {8}\)/.exec(routes)![1]!.match(/[A-Z]\w+/g));
const allowed = new Set([...routes.matchAll(/\("(\/api\/[^"]+)", Route::(\w+)\)/g)].filter((m) => names.has(m[2]!)).map((m) => m[1]!));

const sources = import.meta.glob<string>("../src/**/*.{ts,tsx}", { query: "?raw", import: "default", eager: true });
/** 以 useApi、useMerged、useJoined 訂閱並自動更新的 API */
const live = Object.entries(sources).flatMap(([f, text]) =>
  text
    .split("\n")
    .filter((l) => /\buse(Api|Merged|Joined)</.test(l) && /\bPOLL\b|poll: true/.test(l))
    .flatMap((l) => [...l.matchAll(/["`](\/api\/[a-z0-9_/-]+)/g)].map((m) => ({ f, path: m[1]! }))),
);

describe("自動更新的 API", () => {
  it("titania 都收", () => {
    expect(allowed.size).toBeGreaterThan(35);
    expect(live.length).toBeGreaterThan(60);
    expect(live.filter((x) => !allowed.has(x.path))).toEqual([]);
  });
});
