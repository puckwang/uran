import { packagePage } from "../lib/packages";
import { Txt } from "./ui";

/** 套件名稱：點了在新分頁開啟官方網站的套件頁；沒有單一頁面的 (萬用字元等) 只有文字 */
export function PackageName({ eco, name, className }: { eco: string; name: string; className?: string }) {
  const page = packagePage(eco, name);
  if (page === null) return <Txt className={className} value={name} />;
  return (
    <a className={className} href={page.url} target="_blank" rel="noopener noreferrer" title={`在 ${page.site} 開啟 ${name}`}>
      {name}
    </a>
  );
}
