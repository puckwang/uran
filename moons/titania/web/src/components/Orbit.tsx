/**
 * 執行中的圖示：天王星與繞行的衛星 (裝飾，文字由旁邊的內容說明)。
 * 行星與環是不動的 SVG；衛星前後各一個，只動 transform 與 opacity，由瀏覽器的合成器播放。
 * 後面那個被行星遮住，前面那個只在繞到前方的半圈顯示。
 */
export function Orbit() {
  return (
    <span className="orbit" aria-hidden="true">
      <span className="orbit-moon" />
      <svg width="28" height="28" viewBox="-11 -11 22 22" focusable="false">
        <path className="orbit-ring" d="M-8 0A8 2.2 0 0 1 8 0" transform="rotate(-72)" />
        <circle className="orbit-ball" r="4.6" />
        <path className="orbit-hi" d="M-4.27 -1.7H4.27A4.6 4.6 0 0 1 4.51 -0.9H-4.51A4.6 4.6 0 0 1 -4.27 -1.7Z" />
        <path className="orbit-lo" d="M-4.31 1.6H4.31A4.6 4.6 0 0 1 3.86 2.5H-3.86A4.6 4.6 0 0 1 -4.31 1.6Z" />
        <path className="orbit-ring" d="M-8 0A8 2.2 0 0 0 8 0" transform="rotate(-72)" />
      </svg>
      <span className="orbit-moon orbit-front" />
    </span>
  );
}

/**
 * 還沒有資料的內容：圖示與在等什麼。整塊空白時放大兩倍、置中；`small` 給頁內的一小段。
 * 很快就讀到時不出現 (0.3 秒後才淡入)。表格、同時有好幾個的卡片用骨架 (docs/web/components.md)
 */
export function Waiting({ text, small = false }: { text: string; small?: boolean }) {
  return (
    <div className={small ? "waiting sm" : "waiting"} role="status">
      <span className="waiting-orbit">
        <Orbit />
      </span>
      {text}
    </div>
  );
}
