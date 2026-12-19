import { Icon } from "./Icon";

/** 「⋯」選單的「在新視窗開啟」：安裝成 App 時開成另一個 App 視窗，瀏覽器則開新視窗 (共用同一條即時更新串流) */
export function NewWindowItem({ url, close }: { url: string; close: () => void }) {
  return (
    <button
      type="button"
      role="menuitem"
      className="menu-item"
      onClick={() => {
        close();
        window.open(url, "_blank", "noopener,popup");
      }}
    >
      <Icon name="external" />
      在新視窗開啟
    </button>
  );
}
