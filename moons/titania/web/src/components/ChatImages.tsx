// 對話裡的圖片 (tool 結果裡的、你附加的)：預設按了才讀取 (「⋯」選單可改為自動顯示)，點圖片放大。

import { useHost } from "../lib/hosts";
import { useEffect, useMemo, useRef, useState } from "react";
import { ApiError } from "../api/client";
import type { ChatImage } from "../api/types";
import type { SentFile } from "../lib/chat";
import { cachedImage, dropImage, imageOn, imageSize, loadImage, skippedText, toolImage, uploadedImage, type ImageSource } from "../lib/chatImages";
import { chatImagesAuto } from "../lib/prefs";
import { clean } from "../lib/text";
import { Icon } from "./Icon";
import { Dialog, Spinner } from "./ui";

export function ChatImages({ chat, seq, images }: { chat: string; seq: number; images: readonly { image: ChatImage; n: number }[] }) {
  return (
    <section className="ch-imgs" aria-label="Agent 提供的圖片">
      <span className="dim ch-imgs-h">Agent 提供的圖片</span>
      <div className="ch-imgs-l">
        {images.map(({ image, n }) => (image.skipped ? <span key={n} className="dim ch-img-none">{skippedText(image.skipped)}</span> : <ToolImage key={n} chat={chat} seq={seq} n={n} image={image} />))}
      </div>
    </section>
  );
}

function ToolImage({ chat, seq, n, image }: { chat: string; seq: number; n: number; image: ChatImage }) {
  const source = useMemo(() => toolImage(chat, seq, n), [chat, seq, n]);
  const size = `${image.width}×${image.height}`;
  return <OneImage source={source} label={`圖片 ${n + 1}，${size}`} show="顯示圖片" about={`${size} · ${imageSize(image.bytes)}`} title={`Agent 提供的圖片 (${size})`} dims={image} />;
}

/** 你附加的檔案：圖片可以打開看，其他的只有檔名 */
export function SentFiles({ files }: { files: readonly SentFile[] }) {
  return (
    <ul className="ch-files" aria-label="附加的檔案">
      {files.map((f) => (
        <li key={f.id}>{f.mime === "file" ? <FileChip name={f.name} bytes={f.bytes} /> : <SentImage file={f} />}</li>
      ))}
    </ul>
  );
}

function FileChip({ name, bytes }: { name: string; bytes: number }) {
  return (
    <span className="ch-file">
      <Icon name="doc" size={14} />
      <span className="ch-file-n" title={clean(name)}>
        {clean(name)}
      </span>
      <span className="dim">{imageSize(bytes)}</span>
    </span>
  );
}

function SentImage({ file }: { file: SentFile }) {
  const source = useMemo(() => uploadedImage(file.id), [file.id]);
  const name = clean(file.name);
  return <OneImage source={source} label={name} show={name} about={imageSize(file.bytes)} title={name} dims={null} />;
}

/** `dims`：先知道的寬高；不知道時不留位置 */
function OneImage({ source: from, label, show, about, title, dims }: { source: ImageSource; label: string; show: string; about: string; title: string; dims: { width: number; height: number } | null }) {
  const host = useHost();
  const source = useMemo(() => imageOn(host, from), [host, from]);
  const [auto] = chatImagesAuto.use();
  const [url, setUrl] = useState(() => cachedImage(source));
  const [state, setState] = useState<"idle" | "loading" | "gone" | "error">("idle");
  const [error, setError] = useState("");
  const [zoom, setZoom] = useState(false);
  const button = useRef<HTMLButtonElement>(null);

  const load = async () => {
    setState("loading");
    try {
      const r = await loadImage(source);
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
  const box = dims === null ? undefined : { aspectRatio: `${dims.width} / ${dims.height}`, width: `min(100%, ${Math.min(dims.width, Math.round((320 * dims.width) / dims.height))}px)` };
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
          <img src={url} alt="" decoding="async" onError={() => (dropImage(source), setUrl(null), setError("瀏覽器無法顯示這張圖片"), setState("error"))} />
        ) : (
          <>
            {state === "loading" ? <Spinner size={14} /> : <Icon name="eye" size={14} />}
            <span>
              {state === "loading" ? "讀取中" : state === "error" ? "重試" : show} <span className="dim">{about}</span>
            </span>
          </>
        )}
      </button>
      {state === "error" && (
        <span className="c-bad ch-img-none" role="alert">
          {error}
        </span>
      )}
      <Dialog open={zoom && url !== null} title={title} full onClose={() => setZoom(false)}>
        <div className="ch-img-full">{url !== null && zoom && <img src={url} alt={label} />}</div>
      </Dialog>
    </>
  );
}
