// 共用的小元件：純文字、狀態點、標題列、操作列、按鈕 (送出中)、訊息列、篩選列、下拉與開關、骨架、底部列 (分頁)

import { createContext, useCallback, useContext, useEffect, useId, useLayoutEffect, useRef, useState, type ButtonHTMLAttributes, type FormEvent, type KeyboardEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { ApiError } from "../api/client";
import { BLADE_MIN, BLADE_STEP, bladeMax, clampBlade, loadBladeWidth, setBladeWidth } from "../lib/bladeWidth";
import { errorText, isHostPortError } from "../lib/coreText";
import { endAt, relTime } from "../lib/format";
import { PAGE_SIZES, pageItems, rangeText, usePageSize } from "../lib/paging";
import { useTick } from "../lib/stamp";
import { clean } from "../lib/text";
import { checkHostPort, checkMinutes } from "../lib/validate";
import { useNarrow } from "../lib/viewport";
import { Icon, type IconName } from "./Icon";
import { Select } from "./Select";

/** 伺服器來的文字一律經這裡顯示 */
export function Txt({ value, className }: { value: unknown; className?: string }) {
  return <span className={className}>{clean(value)}</span>;
}

/** 清單的時間：24 小時內為相對時間，其他為日期；完整時間在 title (hover) */
export function When({ ts, now, className }: { ts: string | number | null | undefined; now?: number; className?: string }) {
  const t = relTime(ts, now);
  return (
    <span className={className} title={t.full || undefined}>
      {t.text}
    </span>
  );
}

export type Tone = "ok" | "bad" | "warn" | "run" | "off";

export function Dot({ tone, children }: { tone: Tone; children?: ReactNode }) {
  return <span className={`st st-${tone}`}>{children}</span>;
}

export function PageTitle({ icon, title }: { icon: IconName; title: string }) {
  return (
    <div className="title">
      <span className="title-ic">
        <Icon name={icon} />
      </span>
      <h1>{title}</h1>
    </div>
  );
}

/** 詳細頁的標題：上一層的連結 › 名稱 (瀏覽器的上一頁也可以回去)；`more` 為更多層 (依序接在 parent 後) */
export function DetailTitle({ icon, parent, parentHref, more = [], title }: { icon: IconName; parent: string; parentHref: string; more?: readonly { label: string; href: string }[]; title: ReactNode }) {
  return (
    <div className="title">
      <span className="title-ic">
        <Icon name={icon} />
      </span>
      <nav className="crumb" aria-label="位置">
        {[{ label: parent, href: parentHref }, ...more].map((c) => (
          <span key={c.href} className="crumb-i">
            <a href={c.href}>{c.label}</a>
            <span className="crumb-sep" aria-hidden="true">
              ›
            </span>
          </span>
        ))}
      </nav>
      <h1>{title}</h1>
    </div>
  );
}

/**
 * 頁內的子選單 (設定、稽核)：寬螢幕為左側清單，窄螢幕或 `drop` (內容區放不下) 時為頂部的下拉；
 * `sub` 的項目縮排在上一個項目下 (例：GitLab 的 MR、Issue)
 */
export function SubNav<K extends string>({ label, items, current, tabs = false, drop = false }: { label: string; items: readonly { key: K; label: string; href: string; sub?: boolean }[]; current: K; tabs?: boolean; drop?: boolean }) {
  const narrow = useNarrow();
  if (narrow || drop) {
    return (
      <nav className="subnav subnav-drop" aria-label={label}>
        <Select
          label={label}
          value={current}
          options={items.map((i) => ({ value: i.key, label: i.sub ? `└ ${i.label}` : i.label }))}
          onChange={(k) => {
            const to = items.find((i) => i.key === k);
            if (to) window.location.hash = to.href.replace(/^#/, "");
          }}
        />
      </nav>
    );
  }
  return (
    <nav className={tabs ? "tabs subtabs" : "subnav"} aria-label={label}>
      {items.map((i) => (
        <a
          key={i.key}
          href={i.href}
          className={[i.key === current ? "on" : "", i.sub ? "sub" : ""].filter(Boolean).join(" ") || undefined}
          aria-current={i.key === current ? "page" : undefined}
        >
          {i.label}
        </a>
      ))}
    </nav>
  );
}

export function CmdBar({ children }: { children: ReactNode }) {
  return (
    <div className="cmdbar" role="toolbar" aria-label="操作">
      {children}
    </div>
  );
}

/** 轉圈 (SVG，不用 border-radius)；跟隨文字顏色 */
export function Spinner({ size = 16 }: { size?: number }) {
  return (
    <svg className="spin" width={size} height={size} viewBox="0 0 16 16" aria-hidden="true" focusable="false">
      <circle className="spin-track" cx="8" cy="8" r="6" />
      <path className="spin-arc" d="M8 2a6 6 0 0 1 6 6" />
    </svg>
  );
}

/**
 * 送出中的按鈕：不設 disabled (瀏覽器會讓停用的元素失去焦點)，改用 aria-disabled 並忽略點擊；
 * 完成後才變成停用的 (例如已沒有變更) 維持到焦點離開。
 * 呼叫端在 onClick 先擋 `inert` (preventDefault：submit 按鈕與輸入框的 Enter 也不會再送出)
 */
export function useInert(busy: boolean, disabled = false) {
  const ref = useRef<HTMLButtonElement>(null);
  const [held, setHeld] = useState(false);
  if (busy && !held) setHeld(true);
  useEffect(() => {
    if (held && !busy && document.activeElement !== ref.current) setHeld(false);
  }, [held, busy]);
  const soft = busy || held;
  const inert = busy || disabled;
  return { inert, props: { ref, disabled: inert && !soft, "aria-disabled": (inert && soft) || undefined, onBlur: () => setHeld(false) } };
}

/** 操作列的按鈕；busy 時圖示換成轉圈並停用 */
export function Cmd({ icon, label, onClick, disabled, busy = false, danger = false }: { icon: IconName; label: string; onClick?: () => void; disabled?: boolean; busy?: boolean; danger?: boolean }) {
  const { inert, props } = useInert(busy, disabled);
  return (
    <button {...props} type="button" className={danger ? "cmd danger" : "cmd"} onClick={() => !inert && onClick?.()} aria-busy={busy || undefined}>
      {busy ? <Spinner /> : <Icon name={icon} />}
      {label}
    </button>
  );
}

/** 一般按鈕 (`.btn`)；busy 時顯示轉圈並停用，防止重複送出；paused 為暫時停用 (保留焦點，不轉圈) */
export function Btn({ primary = false, success = false, busy = false, paused = false, disabled, className, children, type = "button", onClick, ...rest }: Omit<ButtonHTMLAttributes<HTMLButtonElement>, "onBlur"> & { primary?: boolean; success?: boolean; busy?: boolean; paused?: boolean }) {
  const { inert, props } = useInert(busy || paused, disabled);
  return (
    <button
      {...rest}
      {...props}
      type={type}
      className={["btn", primary ? "pri" : "", success ? "ok" : "", className ?? ""].filter(Boolean).join(" ")}
      onClick={(e) => (inert ? e.preventDefault() : onClick?.(e))}
      aria-busy={busy || undefined}
    >
      {busy && <Spinner />}
      {children}
    </button>
  );
}

/** 自訂樣式的按鈕 (沒有 `.btn`)：送出中保留焦點 (同 Btn，不轉圈) */
export function PlainBtn({ busy = false, disabled, type = "button", onClick, children, ...rest }: Omit<ButtonHTMLAttributes<HTMLButtonElement>, "onBlur"> & { busy?: boolean }) {
  const { inert, props } = useInert(busy, disabled);
  return (
    <button {...rest} {...props} type={type} onClick={(e) => (inert ? e.preventDefault() : onClick?.(e))} aria-busy={busy || undefined}>
      {children}
    </button>
  );
}

export function CmdSep() {
  return <span className="cmd-sep" aria-hidden="true" />;
}

/** 浮動訊息的共用容器 (右上角，疊在一起時往下排)；有開啟的對話框時移到最上層的對話框內 (模態對話框外的元素看不到也點不到) */
function toastRoot(): HTMLElement {
  let el = document.getElementById("toasts");
  if (!el) {
    el = document.createElement("div");
    el.id = "toasts";
    el.className = "toasts";
    // 成功的訊息 (role=status) 也要被念出：容器本身是 live region
    el.setAttribute("aria-live", "polite");
    document.body.appendChild(el);
  }
  return el;
}

/** 對話框開關後重新安置浮動訊息的容器；`leaving` 是正在關閉或移除的對話框 */
function placeToasts(leaving?: HTMLDialogElement) {
  const open = [...document.querySelectorAll<HTMLDialogElement>("dialog[open]:not(.relogin)")].filter((d) => d !== leaving);
  const host = open.at(-1) ?? document.body;
  const el = toastRoot();
  if (el.parentElement !== host) host.appendChild(el);
}

/** 成功訊息的連結 (例如核准後到稽核查這一筆) */
export interface ToastLink {
  href: string;
  label: string;
}

function Toast({ tone, text, detail, onClose, link }: { tone: "ok" | "bad"; text: string; detail?: string; onClose?: () => void; link?: ToastLink }) {
  const [hidden, setHidden] = useState(false);
  const [open, setOpen] = useState(false);
  const [long, setLong] = useState(false);
  // 進場動畫只播一次：結束後拿掉，對話框開關時移動容器不會重播
  const [entered, setEntered] = useState(false);
  const body = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    if (open) return;
    const measure = () => {
      const b = body.current;
      if (b) setLong(b.scrollHeight > b.clientHeight + 1);
    };
    measure();
    window.addEventListener("resize", measure);
    return () => window.removeEventListener("resize", measure);
  }, [text, open]);
  if (hidden) return null;
  const close = () => {
    setHidden(true);
    onClose?.();
  };
  return (
    <div className={["toast", tone === "bad" ? "bad" : "", entered ? "" : "enter"].filter(Boolean).join(" ")} role={tone === "bad" ? "alert" : "status"} onAnimationEnd={() => setEntered(true)}>
      <Icon name={tone === "bad" ? "alert" : "check"} />
      <span className="toast-b">
        <span ref={body} className={open ? "toast-t" : "toast-t clamp"}>
          {text}
        </span>
        {open && detail && <span className="toast-d">原文：{detail}</span>}
        {link && (
          <a className="toast-link" href={link.href}>
            {link.label}
          </a>
        )}
        {(long || open || detail) && (
          <button type="button" className="toast-more" aria-expanded={open} onClick={() => setOpen(!open)}>
            {open ? "收合" : detail ? "詳細" : "展開"}
          </button>
        )}
      </span>
      <button type="button" className="toast-x" aria-label="關閉" onClick={close}>
        <Icon name="x" />
      </button>
    </div>
  );
}

/**
 * 頁面的訊息：成功與錯誤都浮在右上角 (同一個容器)。
 * 成功幾秒後由 useAction 清除；錯誤留到下次操作或關閉 (`onClose` 清掉來源的錯誤，沒有時只隱藏這一則)。
 * 對話框內的表單錯誤、面板內容的錯誤 (例如找不到) 用 InlineError (留在原位)。
 */
export function MessageBar({ error, notice, onClose, link }: { error: string | null; notice?: string | null; onClose?: () => void; link?: ToastLink | null }) {
  const text = error ?? notice ?? null;
  if (!text) return null;
  const tone = error ? "bad" : "ok";
  // core 的英文錯誤：認得的轉成中文，原文在「詳細」
  const zh = error ? errorText(error) : null;
  // key：文字或種類變了就是新的一則 (重新顯示、收合)
  return createPortal(<Toast key={`${tone}:${text}`} tone={tone} text={clean(zh ?? text)} detail={zh === null ? undefined : clean(text)} onClose={error ? onClose : undefined} link={error ? undefined : (link ?? undefined)} />, toastRoot());
}

/** 留在原位的錯誤：對話框內的表單錯誤 (靠近輸入欄位)、面板內容的錯誤 (讀取失敗時以 onRetry 重試) */
export function InlineError({ error, onRetry }: { error: string | null; onRetry?: () => void }) {
  if (!error) return null;
  return (
    <div className="msgbar" role="alert">
      <Txt value={errorText(error) ?? error} />
      {onRetry && (
        <Btn className="sm" onClick={onRetry}>
          重試
        </Btn>
      )}
    </div>
  );
}

/** 篩選列：寬螢幕直接顯示 (放不下時換行)；窄螢幕收進「篩選 (N)」按鈕，按了才展開。`active`：已套用的篩選數 */
export function Filters({ children, active = 0 }: { children: ReactNode; active?: number }) {
  const narrow = useNarrow();
  const [open, setOpen] = useState(false);
  const id = useId();
  // 地標 (search)：螢幕閱讀器可以直接跳到篩選
  if (!narrow)
    return (
      <div className="filters" role="search" aria-label="篩選">
        {children}
      </div>
    );
  return (
    <div className="filters filters-narrow" role="search" aria-label="篩選">
      <button type="button" className="btn filt-tog" aria-expanded={open} aria-controls={id} onClick={() => setOpen((o) => !o)}>
        <Icon name="filter" />
        {active > 0 ? `篩選 (${active})` : "篩選"}
        <Icon name={open ? "up" : "down"} size={14} />
      </button>
      <div id={id} className="filters-body" hidden={!open}>
        {children}
      </div>
    </div>
  );
}

/** 已套用的篩選數：與預設值不同的個數 */
export function activeCount(pairs: readonly (readonly [unknown, unknown])[]): number {
  return pairs.filter(([v, d]) => v !== d).length;
}

/** 篩選下拉：框內左側為標籤的自製下拉 */
export function Dropdown<V extends string | number>({
  label,
  value,
  options,
  onChange,
}: {
  label: string;
  value: V;
  options: readonly { value: V; label: string }[];
  onChange: (v: V) => void;
}) {
  return <Select className="drop" prefix={label} value={value} options={options} onChange={onChange} />;
}

/** 開關 (role="switch")：外框 32px 高，與輸入框同一列置中 */
export function Switch({ checked, onChange, label, disabled = false }: { checked: boolean; onChange: (v: boolean) => void; label: string; disabled?: boolean }) {
  return (
    <button type="button" role="switch" className="switch" aria-checked={checked} aria-label={label} disabled={disabled} onClick={() => onChange(!checked)}>
      <span className="switch-t" aria-hidden="true" />
    </button>
  );
}

/** 搜尋框：Enter 送出；`submitOnBlur` 時失焦也送出 */
export function SearchBox({
  value,
  onChange,
  placeholder,
  onSubmit,
  label,
  submitOnBlur = false,
  className,
  options,
}: {
  value: string;
  onChange: (v: string) => void;
  placeholder: string;
  onSubmit?: () => void;
  /** 無障礙名稱 (預設同 placeholder) */
  label?: string;
  submitOnBlur?: boolean;
  className?: string;
  /** 建議的值 (瀏覽器依輸入的字篩選)；`note` 為選項旁的小字 */
  options?: readonly { value: string; note: string }[];
}) {
  const list = useId();
  return (
    <form
      className={className ? `fsearch ${className}` : "fsearch"}
      role="search"
      onSubmit={(e) => {
        e.preventDefault();
        onSubmit?.();
      }}
    >
      <Icon name="search" />
      <input
        type="search"
        value={value}
        placeholder={placeholder}
        aria-label={label ?? placeholder}
        spellCheck={false}
        autoCapitalize="none"
        onChange={(e) => onChange(e.target.value)}
        onBlur={submitOnBlur ? () => onSubmit?.() : undefined}
        list={options ? list : undefined}
      />
      {options && (
        <datalist id={list}>
          {options.map((o) => (
            <option key={o.note} value={o.value}>
              {o.note}
            </option>
          ))}
        </datalist>
      )}
    </form>
  );
}

/** 說明的提示 (hover、鍵盤 focus 或按一下顯示)：由 TipLayer 顯示在 top layer，不被捲動容器裁掉、不超出畫面 */
export function InfoTip({ id, text, label = "說明" }: { id: string; text: string; label?: string }) {
  return (
    <span className="set-info">
      <button type="button" className="set-info-btn" aria-label={label} aria-describedby={id} data-tip={text}>
        <Icon name="info" size={14} />
      </button>
      <span role="tooltip" id={id} className="set-info-tip" hidden>
        {text}
      </span>
    </span>
  );
}

/** 複製到剪貼簿的小按鈕 (id、網址、指令)；複製後短暫顯示勾號，螢幕閱讀器讀出「已複製」 */
export function CopyButton({ text, label }: { text: string; label: string }) {
  const [state, setState] = useState<"idle" | "ok" | "bad">("idle");
  useEffect(() => {
    if (state === "idle") return;
    const id = window.setTimeout(() => setState("idle"), 1500);
    return () => window.clearTimeout(id);
  }, [state]);
  return (
    <button
      type="button"
      className="icon-btn copy-btn"
      aria-label={`複製${label}`}
      title={state === "ok" ? "已複製" : state === "bad" ? "無法複製" : `複製${label}`}
      onClick={() => {
        const cb = typeof navigator !== "undefined" ? navigator.clipboard : undefined;
        if (!cb) {
          setState("bad");
          return;
        }
        cb.writeText(text).then(
          () => setState("ok"),
          () => setState("bad"),
        );
      }}
    >
      <Icon name={state === "ok" ? "check" : "copy"} size={14} />
      <span className="sr-only" aria-live="polite">
        {state === "ok" ? "已複製" : state === "bad" ? "無法複製" : ""}
      </span>
    </button>
  );
}

/** 代替文字標籤的圖示：滑過與螢幕閱讀器讀出名稱 (例：開始時間、剩餘時間、tool 次數) */
export function Ii({ name, label, size = 14 }: { name: IconName; label: string; size?: number }) {
  return (
    <span className="ii" role="img" aria-label={label} title={label}>
      <Icon name={name} size={size} />
    </span>
  );
}

/**
 * 提示：圓形的 `!` (警示，黃；`bad` 為紅) 或 `i` (說明)；文字在 hover 或鍵盤 focus 時以 tooltip 顯示，不佔版面。
 * 用來代替直接寫在畫面上的錯誤原因、等待原因與說明
 */
export function Tip({ text, tone = "warn" }: { text: string; tone?: "warn" | "bad" | "info" }) {
  const t = clean(text);
  return (
    <span className={`tipb tip ${tone}`} tabIndex={0} role="img" aria-label={t} data-tip={t}>
      {tone === "info" ? <Icon name="info" size={14} /> : "!"}
    </span>
  );
}

/** 失敗、封鎖、拒絕：圖示加文字 (不只靠顏色) */
export function BadText({ children }: { children: ReactNode }) {
  return (
    <span className="bad-t">
      <Icon name="alert" size={14} />
      {children}
    </span>
  );
}

/** 頁面頂端的狀態列 (auto、學習模式)：狀態、說明、錯誤、按鈕 */
export function StatusBar({ label, className, children, actions, error }: { label: string; className?: string; children: ReactNode; actions?: ReactNode; error?: string | null }) {
  return (
    <div className={className ? `stbar ${className}` : "stbar"} role="status" aria-label={label}>
      {children}
      <span className="stbar-sp" />
      {error && (
        <span className="stbar-e" role="alert">
          <BadText>
            <Txt value={error} />
          </BadText>
        </span>
      )}
      {actions}
    </div>
  );
}


/** CLAUDE.md、settings.json：原地更新，新的 session 立即生效 (不必重建容器)；接在檔案說明 icon 的文字後面 */
export const LIVE_HELP = "儲存後新的 session 立即生效 (執行中的 session 下次啟動時套用)，不必重建容器。";

/** 需要重啟 (WebUI 的「套用並重啟」或 uran start) 才生效 (image 重建、core daemon 重啟等)；partly：收緊的已立即生效 (gitlab.*) */
export function StartHint({ items, partly }: { items: readonly string[]; partly?: boolean }) {
  return (
    <p className="hint warn" role="note">
      <Icon name="alert" size={14} />
      <span>
        {partly && "收緊的變更立即生效；其他"}需要重啟才會生效 (「套用並重啟」，或在終端機執行 <code>uran start</code>){items.length > 0 ? `：${items.join("、")}` : ""}。
      </span>
    </p>
  );
}

/** 一列事實：[標籤, 內容] */
export type Fact = readonly [string, ReactNode];

export interface Risk {
  /** 一句話的風險 (警示框) */
  headline: ReactNode;
  /** 事實：一列一項 */
  facts?: readonly Fact[];
  /** 有條件的提醒 (資訊圖示，不在警示框內)；空字串、null 不顯示 */
  notes?: readonly (string | null | false | undefined)[];
}

/** 警示框 (一句話) + 事實表 + 提醒；放寬或刪除類的對話框共用 */
export function RiskNote({ headline, facts = [], notes = [], tone = "warn" }: Risk & { tone?: "warn" | "plain" }) {
  const shown = notes.filter((n): n is string => typeof n === "string" && n !== "");
  return (
    <div className="risk">
      {tone === "warn" ? (
        <div className="lz-warn">
          <Icon name="alert" />
          <p>{headline}</p>
        </div>
      ) : (
        <p className="dialog-msg">{headline}</p>
      )}
      {facts.length > 0 && (
        <dl className="risk-facts">
          {facts.map(([k, v]) => (
            <div key={k}>
              <dt>{k}</dt>
              <dd>{v}</dd>
            </div>
          ))}
        </dl>
      )}
      {shown.map((n) => (
        <p key={n} className="risk-note">
          <Icon name="info" size={14} />
          <span>{n}</span>
        </p>
      ))}
    </div>
  );
}

/**
 * 放寬類操作 (啟動 auto、開始學習模式) 的確認對話框：警示說明、分鐘數 (範圍與單位)、預計結束時間。
 * onSubmit 丟出錯誤時顯示在欄位下方，成功才關閉。
 */
export function MinutesDialog({
  open,
  title,
  risk,
  max,
  initial,
  confirmLabel,
  hostPort,
  startsLater = false,
  onClose,
  onSubmit,
}: {
  open: boolean;
  title: string;
  risk: Risk;
  max: number;
  initial: number;
  confirmLabel: string;
  /** 轉送：另外輸入主機的 port (初始值；空字串時要使用者輸入) */
  hostPort?: string;
  /** 送出後要等一段時間才開始計時 (讓 Agent 修改)：不寫結束的時刻 */
  startsLater?: boolean;
  onClose: () => void;
  onSubmit: (minutes: number, hostPort?: number) => Promise<void>;
}) {
  const [minutes, setMinutes] = useState(String(initial));
  const [host, setHost] = useState(hostPort ?? "");
  const [err, setErr] = useState<string | null>(null);
  const [hostErr, setHostErr] = useState<string | null>(null);
  const [formErr, setFormErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // 對話框一直開著時，結束的時刻跟著往後
  useTick(10_000);
  const endId = useId();
  const check = (s: string) => checkMinutes(s, max);
  const valid = check(minutes) === null;
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const local = check(minutes);
    const localHost = hostPort === undefined ? null : checkHostPort(host);
    setErr(local);
    setHostErr(localHost);
    setFormErr(null);
    if (local || localHost || busy) return;
    setBusy(true);
    try {
      await onSubmit(Number(minutes), hostPort === undefined ? undefined : Number(host));
      onClose();
    } catch (x) {
      const msg = x instanceof ApiError ? x.message : "請求失敗";
      const field = x instanceof ApiError ? x.field : undefined;
      if (hostPort !== undefined && (field === "host_port" || isHostPortError(msg))) setHostErr(msg);
      else if (field === "minutes") setErr(msg);
      else setFormErr(msg);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog open={open} title={title} onClose={onClose}>
      <form onSubmit={(e) => void submit(e)} noValidate>
        <div className="dialog-b">
        <RiskNote {...risk} />
        <div className="field">
          <label className="field-c">
            <span className="field-l">期間</span>
            <span className="lz-min">
              <input name="minutes" inputMode="numeric" value={minutes} aria-describedby={endId} onChange={(e) => setMinutes(e.target.value)} autoFocus />
              <span className="lz-unit">分鐘 (1–{max})</span>
            </span>
          </label>
          <span id={endId} className="lz-end" aria-live="polite">
            {!valid ? "" : startsLater ? `開始後 ${Number(minutes)} 分鐘結束` : `將於 ${endAt(Number(minutes))} 結束`}
          </span>
          {err && (
            <span className="field-e" role="alert">
              <Txt value={errorText(err) ?? err} />
            </span>
          )}
        </div>
        {hostPort !== undefined && (
          <div className="field">
            <label className="field-c">
              <span className="field-l">主機 port</span>
              <input name="host_port" inputMode="numeric" value={host} onChange={(e) => setHost(e.target.value)} />
            </label>
            {hostErr && (
              <span className="field-e" role="alert">
                <Txt value={errorText(hostErr) ?? hostErr} />
              </span>
            )}
          </div>
        )}
        <InlineError error={formErr} />
        </div>
        <div className="dialog-f">
          <Btn type="submit" primary busy={busy}>
            {confirmLabel}
          </Btn>
          <Btn onClick={onClose}>取消</Btn>
        </div>
      </form>
    </Dialog>
  );
}

/** 沒有分頁的表格底部：總筆數 (與 Pager 的位置、樣式相同) */
export function GridCount({ n, label = "筆" }: { n: number; label?: string }) {
  return (
    <div className="foot">
      <span className="foot-sp" />
      <span className="foot-range">
        共 {n} {label}
      </span>
    </div>
  );
}

/**
 * 底部固定列。左側：每頁筆數、目前範圍與總筆數 (`1 - 50 / 73`)、已選筆數；右側：上一頁、頁碼 (最多 7 個位置)、下一頁。
 * 每頁筆數是所有清單共用的偏好 (usePageSize)；換筆數時各清單自行回到第 1 頁。
 */
export function Pager({ page, pages, total, onPage, selected = 0, hideSingle = false }: { page: number; pages: number; total: number; onPage: (p: number) => void; selected?: number; hideSingle?: boolean }) {
  const [size, setSize] = usePageSize();
  // 卡片清單：筆數不到最小的每頁筆數時只顯示總數 (沒有可換的頁，也不用換每頁筆數)
  if (hideSingle && pages <= 1 && total <= PAGE_SIZES[0]) return <GridCount n={total} />;
  return (
    <div className="foot">
      <PageNav page={page} pages={pages} onPage={onPage} />
      <span className="foot-sp" />
      {selected > 0 && <span className="foot-sel">已選 {selected} 筆</span>}
      <span className="foot-range">{rangeText(page, size, total)}</span>
      <label className="foot-size">
        每頁
        <select aria-label="每頁筆數" value={String(size)} onChange={(e) => setSize(PAGE_SIZES.find((s) => String(s) === e.target.value) ?? size)}>
          {PAGE_SIZES.map((s) => (
            <option key={s} value={String(s)}>
              {s}
            </option>
          ))}
        </select>
        筆
      </label>
    </div>
  );
}

function PageNav({ page, pages, onPage }: { page: number; pages: number; onPage: (p: number) => void }) {
  return (
      <nav className="pager" aria-label="分頁">
        <button type="button" className="pg" aria-label="上一頁" disabled={page <= 1} onClick={() => onPage(page - 1)}>
          <Icon name="prev" />
        </button>
        {pageItems(page, pages).map((p, i) =>
          p === "gap" ? (
            <span key={`gap-${i}`} className="pg-gap" aria-hidden="true">
              …
            </span>
          ) : (
            <button key={p} type="button" className={p === page ? "pg on" : "pg"} aria-label={`第 ${p} 頁`} aria-current={p === page ? "page" : undefined} onClick={() => onPage(p)}>
              {p}
            </button>
          ),
        )}
        <button type="button" className="pg" aria-label="下一頁" disabled={page >= pages} onClick={() => onPage(page + 1)}>
          <Icon name="next" />
        </button>
      </nav>
  );
}

/** 使用者觸發的載入進行中 (重新整理、換頁、篩選)：表格上方的細進度條；背景輪詢不顯示 */
export function LoadBar({ on }: { on: boolean }) {
  return <div className={on ? "loadbar on" : "loadbar"} role={on ? "progressbar" : undefined} aria-label={on ? "載入中" : undefined} />;
}

/** 骨架列 (第一次載入)：寬度由 CSS 依欄位位置變化 */
export function SkeletonRows({ cols, rows = 8 }: { cols: number; rows?: number }) {
  return (
    <>
      {Array.from({ length: rows }, (_, r) => (
        <tr key={r} className="skel-row">
          {Array.from({ length: cols }, (_, c) => (
            <td key={c}>
              {/* 第一格給螢幕閱讀器「載入中」，其餘只是外觀 */}
              {r === 0 && c === 0 && <span className="sr-only">載入中</span>}
              <span className="skel" aria-hidden="true" />
            </td>
          ))}
        </tr>
      ))}
    </>
  );
}

/** 沒有資料的列；loading (還沒有資料) 時改顯示骨架 */
/** 表單卡片的骨架列 (設定第一次載入：與「沒有值」分得出來) */
export function FormSkeleton({ rows }: { rows: number }) {
  return (
    <>
      {Array.from({ length: rows }, (_, i) => (
        <div key={i} className="frow-skel" aria-hidden="true">
          <span className="skel skel-line" />
        </div>
      ))}
    </>
  );
}

/** 清單讀不到 (還沒有資料)：與「沒有資料」分得出來；原因在 `!` (頁面的錯誤訊息關掉後仍看得到) */
export function LoadFailed({ error, onRetry }: { error: string; onRetry: () => void }) {
  return (
    <>
      <BadText>讀取失敗</BadText> <Tip tone="bad" text={errorText(error) ?? error} />
      <span className="empty-act">
        <Btn className="sm" onClick={onRetry}>
          重試
        </Btn>
      </span>
    </>
  );
}

/** 表格沒有列：第一次載入時為骨架列，讀取失敗 (`error`) 時可重試，之後為「沒有資料」；`children` 為空狀態的動作 (例如新增) */
export function Empty({ cols, rows, loading, error = null, onRetry, children }: { cols: number; rows?: number; loading: boolean; error?: string | null; onRetry?: () => void; children?: ReactNode }) {
  if (loading) return <SkeletonRows cols={cols} rows={rows} />;
  if (error !== null && onRetry)
    return (
      <tr>
        <td colSpan={cols} className="empty">
          <LoadFailed error={error} onRetry={onRetry} />
        </td>
      </tr>
    );
  return (
    <tr>
      <td colSpan={cols} className="empty">
        沒有資料
        {children && <span className="empty-act">{children}</span>}
      </td>
    </tr>
  );
}

/**
 * 原生 <dialog> (showModal)：Esc 與取消會呼叫 onClose。
 * 標題與底部按鈕 (`.dialog-f`) 一直看得到；內容放在 `.dialog-b`，比視窗高時只有它捲動
 * (`.dialog-b` 與 `.dialog-f` 可以都在 <form> 裡：form 也是直向的 flex)。
 */
/** `focus`：開啟時的焦點 (selector；省略為第一個輸入欄位)。`closeIcon`、`closeLabel`：右上角按鈕 (預設為 × 關閉；全畫面的編輯區為縮小) */
export function Dialog({ open, title, onClose, children, wide = false, full = false, closeIcon = "x", closeLabel = "關閉", focus }: { open: boolean; title: string; onClose: () => void; children: ReactNode; focus?: string; wide?: boolean; full?: boolean; closeIcon?: IconName; closeLabel?: string }) {
  const ref = useRef<HTMLDialogElement>(null);
  // 開啟它的元素：關閉後焦點回到這裡 (還在畫面上、焦點沒有被移到別處時)
  const opener = useRef<HTMLElement | null>(null);
  // 瀏覽器自己關閉的次數 (連按兩次 Esc 時 cancel 擋不住)：呼叫端仍是 open (例如改過的內容先問) 就重新開啟
  const [closed, setClosed] = useState(0);
  const restore = () => {
    const el = opener.current;
    opener.current = null;
    const active = document.activeElement;
    if (el && el.isConnected && (active === null || active === document.body || ref.current?.contains(active))) el.focus({ preventScroll: true });
  };
  useEffect(() => {
    const d = ref.current;
    if (!d) return;
    if (open && !d.open) {
      opener.current = document.activeElement instanceof HTMLElement && document.activeElement !== document.body ? document.activeElement : null;
      d.showModal();
      placeToasts();
      // showModal 會把焦點移到第一個可聚焦的元素 (關閉鈕)：改到第一個輸入欄位 (React 的 autoFocus 在 showModal 前就執行了)
      d.querySelector<HTMLElement>(focus ?? ".dialog-h ~ * :is(input:not([type=hidden]), textarea, select)")?.focus();
    }
    if (!open && d.open) {
      d.close();
      placeToasts(d);
      restore();
    }
  }, [open, closed]);
  // 卸載 (例如換頁) 時不會呼叫 close：浮動訊息的容器在這個對話框內時先移出 (其他對話框不動，避免移進正要移除的對話框)
  useLayoutEffect(() => {
    const d = ref.current;
    return () => {
      if (d && document.getElementById("toasts")?.parentElement === d) placeToasts(d);
    };
  }, []);
  return (
    <dialog
      ref={ref}
      className={["dialog", wide ? "wide" : "", full ? "full" : ""].filter(Boolean).join(" ")}
      aria-label={title}
      // Esc：只通知呼叫端，由 open 決定關不關 (檔案欄位的 cancel 不算)
      onCancel={(e) => {
        if (e.target !== e.currentTarget) return;
        e.preventDefault();
        onClose();
      }}
      onClose={() => {
        // open 改為 false 而關閉的，上面已處理。close 事件是非同步的：關閉後馬上又開啟時，事件到的時候對話框已重新開啟，不當成瀏覽器關閉
        if (!open || ref.current?.open) return;
        if (ref.current) placeToasts(ref.current);
        onClose();
        restore();
        setClosed((n) => n + 1);
      }}
    >
      {open && (
        <>
          <div className="dialog-h">
            <h2>{title}</h2>
            <button type="button" className="icon-btn" aria-label={closeLabel} title={closeLabel} onClick={onClose}>
              <Icon name={closeIcon} />
            </button>
          </div>
          {children}
        </>
      )}
    </dialog>
  );
}

/**
 * 確認對話框：`message` 不為 null 時開啟；只有按「確認」才呼叫 onConfirm (取消、Esc、關閉都不會)。
 * message 是一句話 (danger 時放在警示框)；facts、notes 同 RiskNote。
 */
export function Confirm({
  message,
  title,
  confirmLabel,
  onConfirm,
  onCancel,
  danger = false,
  facts,
  notes,
  typeName,
}: {
  message: string | null;
  title: string;
  confirmLabel: string;
  onConfirm: () => void;
  onCancel: () => void;
  danger?: boolean;
  facts?: readonly Fact[];
  notes?: Risk["notes"];
  /** 移除類：要輸入這個名稱 (位元組完全相等) 才能確認 */
  typeName?: string;
}) {
  const [typed, setTyped] = useState("");
  const open = message !== null;
  useEffect(() => {
    if (!open) setTyped("");
  }, [open]);
  const blocked = typeName !== undefined && typed !== typeName;
  return (
    <Dialog open={open} title={title} onClose={onCancel}>
      <div className="dialog-b">
        <RiskNote headline={<Txt value={message} />} facts={facts} notes={notes} tone={danger ? "warn" : "plain"} />
        {typeName !== undefined && (
          <Field label={`輸入 ${clean(typeName)} 確認`}>
            <input name="confirm_name" className="mono" value={typed} maxLength={typeName.length + 16} onChange={(e) => setTyped(e.target.value)} spellCheck={false} autoCapitalize="none" autoComplete="off" />
          </Field>
        )}
      </div>
      <div className="dialog-f">
        <Btn primary={!danger} className={danger ? "danger" : undefined} disabled={blocked} onClick={onConfirm}>
          {confirmLabel}
        </Btn>
        <button type="button" className="btn" onClick={onCancel} autoFocus>
          取消
        </button>
      </div>
    </Dialog>
  );
}

/**
 * 頁內的區段導覽 (長頁面)：按了捲到該區段並移動焦點。
 * 路由用 hash，所以不用 `<a href="#id">`；區段需有 `id` 與 `tabIndex={-1}`。
 */
export function SectionNav({ label, items }: { label: string; items: readonly { id: string; label: string }[] }) {
  return (
    <nav className="secnav" aria-label={label}>
      {items.map((i) => (
        <button
          key={i.id}
          type="button"
          className="secnav-b"
          onClick={() => {
            const el = document.getElementById(i.id);
            if (!el) return;
            el.scrollIntoView({ block: "start" });
            el.focus({ preventScroll: true });
          }}
        >
          {i.label}
        </button>
      ))}
    </nav>
  );
}

/** 分頁列 (`TabList`) 中一個分頁的 id；內容以 `role="tabpanel"`、`id={panel}`、`aria-labelledby={tabId(panel, 目前的分頁)}` 對應 */
export const tabId = (panel: string, key: string) => `${panel}-${key}`;

/** 分頁列：←→、Home、End 切換，Tab 只停在目前的分頁 */
export function TabList<K extends string>({ label, items, current, onPick, panel, className, tabClass }: { label: string; items: readonly { key: K; label: string }[]; current: K; onPick: (k: K) => void; panel: string; className: string; tabClass: (on: boolean) => string }) {
  const onKey = (e: KeyboardEvent<HTMLDivElement>) => {
    // Alt+←→、Cmd+←→ 是瀏覽器的上一頁、下一頁
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    const i = items.findIndex((t) => t.key === current);
    const to = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: items.length - 1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    const next = items[(to + items.length) % items.length]!;
    onPick(next.key);
    document.getElementById(tabId(panel, next.key))?.focus();
  };
  return (
    <div className={className} role="tablist" aria-label={label} onKeyDown={onKey}>
      {items.map((t) => (
        <button key={t.key} id={tabId(panel, t.key)} type="button" role="tab" aria-selected={current === t.key} aria-controls={panel} tabIndex={current === t.key ? 0 : -1} className={tabClass(current === t.key)} onClick={() => onPick(t.key)}>
          {t.label}
        </button>
      ))}
    </div>
  );
}

/** 可排序的欄位標題：按一下排序，再按反向 */
export function SortTh<K extends string>({ k, label, sort, onSort, className }: { k: K; label: string; sort: { key: K; dir: 1 | -1 } | null; onSort: (k: K) => void; className?: string }) {
  const on = sort !== null && sort.key === k;
  return (
    <th className={className} aria-sort={on ? (sort!.dir < 0 ? "descending" : "ascending") : undefined}>
      <button type="button" className="th-sort" onClick={() => onSort(k)}>
        {label}
        <span className="th-sort-i" aria-hidden="true">
          {on ? (sort!.dir < 0 ? "↓" : "↑") : ""}
        </span>
      </button>
    </th>
  );
}

/**
 * 表單欄位。`help` 有值時名稱旁加 ⓘ：外框改用 <div> (說明鈕在 <label> 內會變成它標示的控制項)，
 * 名稱以 <label htmlFor={htmlFor}> 指向控制項 (下拉沒有 htmlFor，名稱由 Select 的 label 提供)
 */
export function Field({ label, error, children, help, htmlFor }: { label: string; error?: string | null; children: ReactNode; help?: string; htmlFor?: string }) {
  const helpId = useId();
  return (
    <div className="field">
      {help ? (
        <div className="field-c">
          <span className="field-l">
            {htmlFor ? <label htmlFor={htmlFor}>{label}</label> : label}
            <InfoTip id={helpId} text={help} label={`${label}的說明`} />
          </span>
          {children}
        </div>
      ) : (
        <label className="field-c">
          <span className="field-l">{label}</span>
          {children}
        </label>
      )}
      {error && (
        <span className="field-e" role="alert">
          <Txt value={errorText(error) ?? error} />
        </span>
      )}
    </div>
  );
}

/**
 * 下拉的欄位：外框不用 <label> (點選項時 label 會把點擊轉給下拉按鈕，又把它打開)；名稱由 Select 的 label 提供
 */
export function SelectField<V extends string | number>({ label, name, value, options, onChange, disabled, error }: { label: string; name?: string; value: V; options: readonly { value: V; label: string }[]; onChange: (v: V) => void; disabled?: boolean; error?: string | null }) {
  return (
    <div className="field">
      <div className="field-c">
        <span className="field-l" aria-hidden="true">
          {label}
        </span>
        <Select name={name} label={label} value={value} options={options} onChange={onChange} disabled={disabled} />
      </div>
      {error && (
        <span className="field-e" role="alert">
          <Txt value={errorText(error) ?? error} />
        </span>
      )}
    </div>
  );
}

/** 正在輸入文字 (含注音等組字中)：Esc 不關閉側邊面板，免得打到一半的內容不見 */
function typing(e: globalThis.KeyboardEvent): boolean {
  if (e.isComposing) return true;
  const t = e.target;
  return t instanceof HTMLTextAreaElement || (t instanceof HTMLInputElement && !["checkbox", "radio", "button", "submit"].includes(t.type));
}

/** 右側面板標題列額外的按鈕 (總覽：放大到視窗的 50%)；有提供時寬度由頁面決定，不顯示拖曳的握把 */
export const BladeTools = createContext<ReactNode>(null);

/**
 * 右側面板：左緣可以拖曳調整寬度 (鍵盤：左右鍵 32px、Home、End；雙擊回到預設 55%)，寬度存在 localStorage。
 * 寬度以 constructable stylesheet 的 CSS 變數套用 (lib/bladeWidth)，不產生 style 屬性 (CSP)。
 */
export function Blade({ title, sub, onClose, children }: { title: ReactNode; sub?: ReactNode; onClose: () => void; children: ReactNode }) {
  const ref = useRef<HTMLElement>(null);
  const drag = useRef(false);
  const tools = useContext(BladeTools);
  const [size, setSize] = useState<{ now: number; max: number } | null>(null);
  const total = () => ref.current?.parentElement?.clientWidth ?? 0;
  const measure = useCallback(() => {
    const el = ref.current;
    const parent = el?.parentElement;
    if (!el || !parent) return;
    setSize({ now: Math.round(el.getBoundingClientRect().width), max: bladeMax(parent.clientWidth) });
  }, []);
  useLayoutEffect(() => {
    loadBladeWidth();
    measure();
    const el = ref.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    if (el.parentElement) ro.observe(el.parentElement);
    return () => ro.disconnect();
  }, [measure]);
  // Esc 關閉 (有開著的對話框時讓對話框處理)；關閉後焦點回到開啟前的元素 (例如看板的卡片連結)
  const close = useRef(onClose);
  close.current = onClose;
  useEffect(() => {
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    // 焦點移進側邊欄 (鍵盤使用者不必 Tab 過整頁)；關閉時回到開啟前的元素
    if (!ref.current?.contains(document.activeElement)) ref.current?.querySelector<HTMLElement>(".blade-h h2")?.focus({ preventScroll: true });
    const onEsc = (e: globalThis.KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented || typing(e) || document.querySelector("dialog[open]")) return;
      close.current();
    };
    document.addEventListener("keydown", onEsc);
    return () => {
      document.removeEventListener("keydown", onEsc);
      if (opener?.isConnected && (document.activeElement === document.body || document.activeElement === null)) opener.focus();
    };
  }, []);
  const resize = (px: number, persist = true) => setBladeWidth(clampBlade(px, total()), persist);
  const fromPointer = (x: number) => (ref.current?.parentElement?.getBoundingClientRect().right ?? x) - x;
  const onKey = (e: KeyboardEvent<HTMLDivElement>) => {
    // 目前的實際寬度 (連按時 state 可能還沒更新)
    const now = ref.current?.getBoundingClientRect().width ?? BLADE_MIN;
    const next = { ArrowLeft: now + BLADE_STEP, ArrowRight: now - BLADE_STEP, Home: BLADE_MIN, End: bladeMax(total()) }[e.key];
    if (next === undefined) return;
    e.preventDefault();
    resize(next);
  };
  return (
    <aside ref={ref} className="blade" aria-label="詳細">
      <div
        className="blade-grip"
        hidden={tools !== null}
        role="separator"
        aria-orientation="vertical"
        aria-label="調整面板寬度"
        aria-valuemin={BLADE_MIN}
        aria-valuemax={size?.max ?? BLADE_MIN}
        aria-valuenow={size?.now ?? BLADE_MIN}
        tabIndex={0}
        title="拖曳調整寬度；雙擊回到預設"
        onKeyDown={onKey}
        onDoubleClick={() => setBladeWidth(null)}
        onPointerDown={(e) => {
          if (e.button !== 0) return;
          e.preventDefault();
          e.currentTarget.setPointerCapture(e.pointerId);
          drag.current = true;
        }}
        onPointerMove={(e) => {
          if (drag.current) resize(fromPointer(e.clientX), false);
        }}
        onPointerUp={(e) => {
          if (!drag.current) return;
          drag.current = false;
          e.currentTarget.releasePointerCapture(e.pointerId);
          resize(fromPointer(e.clientX));
        }}
        onPointerCancel={() => {
          drag.current = false;
        }}
      />
      <div className="blade-in">
        <div className="blade-h">
          <h2 tabIndex={-1}>{title}</h2>
          {tools}
          <button type="button" className="icon-btn" aria-label="關閉" onClick={onClose}>
            <Icon name="x" />
          </button>
        </div>
        {sub && <div className="blade-sub">{sub}</div>}
        {children}
      </div>
    </aside>
  );
}
