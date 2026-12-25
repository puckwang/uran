// 套件在官方網站的頁面 (npm、NuGet、PyPI)。

import type { Ecosystem } from "../api/types";

const SCOPED = /^(?:@[A-Za-z0-9_~-][A-Za-z0-9._~-]*\/)?[A-Za-z0-9_~-][A-Za-z0-9._~-]*$/;
const PLAIN = /^[A-Za-z0-9_][A-Za-z0-9._-]*$/;

const SITES: Record<Ecosystem, { site: string; name: RegExp; url: (name: string) => string }> = {
  npm: { site: "npmjs.com", name: SCOPED, url: (n) => `https://www.npmjs.com/package/${n}` },
  nuget: { site: "nuget.org", name: PLAIN, url: (n) => `https://www.nuget.org/packages/${n}` },
  pypi: { site: "pypi.org", name: PLAIN, url: (n) => `https://pypi.org/project/${n}/` },
};

/**
 * 套件頁的網址；不是單一套件 (萬用字元) 或認不得時為 null。
 * 名稱來自 agent 的請求：只收不需編碼的字元，每段不以 `.` 開頭，不會離開套件頁的路徑。
 */
export function packagePage(eco: string, name: string): { site: string; url: string } | null {
  if (!Object.hasOwn(SITES, eco) || name.length > 214) return null;
  const s = SITES[eco as Ecosystem];
  return s.name.test(name) ? { site: s.site, url: s.url(name) } : null;
}
