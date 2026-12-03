// 線條圖示 (16×16，stroke 跟隨文字顏色)

const PATHS = {
  home: ["M2 7l6-5 6 5v7H10V9.5H6V14H2z"],
  bot: ["M4.5 5h7a2 2 0 0 1 2 2v4.5a2 2 0 0 1-2 2h-7a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2z", "M8 2v3M5.5 9h.01M10.5 9h.01M6 11.5h4"],
  list: ["M5 4h9M5 8h9M5 12h9M2 4h.01M2 8h.01M2 12h.01"],
  shield: ["M8 1.5l5.5 2v4c0 3.5-2.5 6-5.5 7-3-1-5.5-3.5-5.5-7v-4z", "M5.5 8l2 2 3-3.5"],
  doc: ["M4 1.5h5.5L13 5v9.5H4z", "M9.5 1.5V5H13M6 8.5h5M6 11h5"],
  gear: [
    "M8 5.8a2.2 2.2 0 1 1 0 4.4 2.2 2.2 0 0 1 0-4.4z",
    "M8 1.5v2M8 12.5v2M1.5 8h2M12.5 8h2M3.4 3.4l1.4 1.4M11.2 11.2l1.4 1.4M3.4 12.6l1.4-1.4M11.2 4.8l1.4-1.4",
  ],
  add: ["M8 2.5v11M2.5 8h11"],
  refresh: ["M13 8a5 5 0 1 1-1.5-3.6M13 2.5v3h-3"],
  x: ["M3.5 3.5l9 9M12.5 3.5l-9 9"],
  search: ["M7 2.5a4.5 4.5 0 1 1 0 9 4.5 4.5 0 0 1 0-9z", "M10.5 10.5L14 14"],
  filter: ["M2 3h12L9.5 8.5V13l-3 1.5V8.5z"],
  bell: ["M4 11V7a4 4 0 0 1 8 0v4l1.5 1.5h-11zM6.5 14h3"],
  menu: ["M2.5 4h11M2.5 8h11M2.5 12h11"],
  check: ["M3 8.5l3.2 3L13 4.5"],
  logout: ["M6 2.5H3v11h3M10 5l3 3-3 3M13 8H6.5"],
  key: ["M5.5 7.5a3 3 0 1 1 0 .01z", "M8.3 8.5H14M12 8.5v2.5M14 8.5v2"],
  globe: ["M8 1.5a6.5 6.5 0 1 1 0 13 6.5 6.5 0 0 1 0-13z", "M1.5 8h13M8 1.5c2 2 2.5 4 2.5 6.5S10 12.5 8 14.5C6 12.5 5.5 10.5 5.5 8S6 3.5 8 1.5z"],
  box: ["M2 5l6-3 6 3v6l-6 3-6-3z", "M2 5l6 3 6-3M8 8v6"],
  prev: ["M10 3.5L5.5 8l4.5 4.5"],
  next: ["M6 3.5l4.5 4.5L6 12.5"],
  down: ["M4 6l4 4 4-4"],
  sun: ["M8 5.2a2.8 2.8 0 1 1 0 5.6 2.8 2.8 0 0 1 0-5.6z", "M8 1.5v1.5M8 13v1.5M1.5 8H3M13 8h1.5M3.4 3.4l1 1M11.6 11.6l1 1M3.4 12.6l1-1M11.6 4.4l1-1"],
  moon: ["M13.5 9.5A5.5 5.5 0 0 1 6.5 2.5a5.5 5.5 0 1 0 7 7z"],
  server: ["M2.5 2.5h11v4.5h-11zM2.5 9h11v4.5h-11z", "M5 4.75h.01M5 11.25h.01M8 4.75h3M8 11.25h3"],
  alert: ["M8 2l6.5 11.5h-13z", "M8 6.5v3M8 11.5h.01"],
  info: ["M8 1.5a6.5 6.5 0 1 1 0 13 6.5 6.5 0 0 1 0-13z", "M8 7v4.5M8 4.75h.01"],
  play: ["M5 3l8 5-8 5z"],
  stop: ["M4 4h8v8H4z"],
  log: ["M3 2.5h10v11H3z", "M5.5 5.5h5M5.5 8h5M5.5 10.5h3"],
  external: ["M9 2.5h4.5V7M13.5 2.5L7.5 8.5M11.5 9.5v4h-9v-9h4"],
  contrast: ["M8 4.5a3.5 3.5 0 1 1 0 7 3.5 3.5 0 0 1 0-7z", "M8 4.5v7M9.5 6v4M11 7v2", "M8 1v1.5M8 13.5V15M1 8h1.5M13.5 8H15M3 3l1.1 1.1M11.9 11.9L13 13M3 13l1.1-1.1M11.9 4.1L13 3"],
} as const;

export type IconName = keyof typeof PATHS;

export function Icon({ name, size = 16 }: { name: IconName; size?: number }) {
  return (
    <svg className="icon" width={size} height={size} viewBox="0 0 16 16" aria-hidden="true" focusable="false">
      {PATHS[name].map((d) => (
        <path key={d} d={d} />
      ))}
    </svg>
  );
}
