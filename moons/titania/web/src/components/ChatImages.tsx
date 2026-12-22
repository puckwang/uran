// tool 結果裡的圖片：預設按了才讀取 (「⋯」選單可改為自動顯示)，點圖片放大。

import { useEffect, useRef, useState } from "react";
import { ApiError } from "../api/client";
import type { ChatImage } from "../api/types";
import { cachedImage, dropImage, imageSize, loadImage, skippedText } from "../lib/chatImages";
import { chatImagesAuto } from "../lib/prefs";
import { Icon } from "./Icon";
import { Dialog, Spinner } from "./ui";

export function ChatImages({ chat, seq, images }: { chat: string; seq: number; images: readonly { image: ChatImage; n: number }[] }) {
  return (
    <section className="ch-imgs" aria-label="Agent 提供的圖片">
      <span className="dim ch-imgs-h">Agent 提供的圖片</span>
      <div className="ch-imgs-l">
        {images.map(({ image, n }) => (image.skipped ? <span key={n} className="dim ch-img-none">{skippedText(image.skipped)}</span> : <OneImage key={n} chat={chat} seq={seq} n={n} image={image} />))}
      </div>
    </section>
  );
}

function OneImage({ chat, seq, n, image }: { chat: string; seq: number; n: number; image: ChatImage }) {
  const [auto] = chatImagesAuto.use();
  const [url, setUrl] = useState(() => cachedImage(chat, seq, n));
  const [state, setState] = useState<"idle" | "loading" | "gone" | "error">("idle");
  const [error, setError] = useState("");
  const [zoom, setZoom] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const label = `圖片 ${n + 1}，${image.width}×${image.height}`;

  const load = async () => {
    setState("loading");
    try {
      const r = await loadImage(chat, seq, n);
      if (r === "gone") return setState("gone");
      if (r === "bad") {
        setError("圖片的內容無法顯示");
        return setState("error");
      }
      setUrl(r.url);
      setState("idle");
    } catch (e) {
      setError(e instanceof ApiError ? e.message : "圖片讀取失敗");
      setState("error");
    }
  };

  // 自動顯示：捲到附近才讀
  useEffect(() => {
    const el = button.current;
    if (auto !== "auto" || url !== null || state !== "idle" || !el) return;
    const io = new IntersectionObserver((seen) => seen.some((x) => x.isIntersecting) && void load(), { rootMargin: "200px" });
    io.observe(el);
    return () => io.disconnect();
  }, [auto, url, state]);

  if (state === "gone") return <span className="dim ch-img-none">圖片已清除</span>;
  // 先依寬高留位置，載入後內容不跳動
  const box = { aspectRatio: `${image.width} / ${image.height}`, width: `min(100%, ${Math.min(image.width, Math.round((320 * image.width) / image.height))}px)` };
  return (
    <>
      <button
        ref={button}
        type="button"
        className={url === null ? "ch-img" : "ch-img on"}
        style={url === null && auto !== "auto" ? undefined : box}
        aria-label={url === null ? `顯示${label}` : `放大${label}`}
        disabled={state === "loading"}
        onClick={() => (url === null ? void load() : setZoom(true))}
      >
        {url !== null ? (
          <img src={url} alt="" decoding="async" onError={() => (dropImage(chat, seq, n), setUrl(null), setError("瀏覽器無法顯示這張圖片"), setState("error"))} />
        ) : (
          <>
            {state === "loading" ? <Spinner size={14} /> : <Icon name="eye" size={14} />}
            <span>
              {state === "loading" ? "讀取中" : state === "error" ? "重試" : "顯示圖片"} <span className="dim">{`${image.width}×${image.height} · ${imageSize(image.bytes)}`}</span>
            </span>
          </>
        )}
      </button>
      {state === "error" && (
        <span className="c-bad ch-img-none" role="alert">
          {error}
        </span>
      )}
      <Dialog open={zoom && url !== null} title={`Agent 提供的圖片 (${image.width}×${image.height})`} full onClose={() => setZoom(false)}>
        <div className="ch-img-full">{url !== null && zoom && <img src={url} alt={label} />}</div>
      </Dialog>
    </>
  );
}
