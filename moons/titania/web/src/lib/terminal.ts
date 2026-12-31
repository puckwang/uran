// 只能在終端機改的設定：在哪台執行、指令、改了會怎樣 (docs/web/components.md「只能在終端機改」)。
// 指令來自這裡的固定範本，帶入的值一律經過 arg 或 lit；畫面在 components/TerminalOnly。

import type { AccessView } from "../api/types";

export interface Step {
  /** `uran` 開頭的指令；資料目錄由 withHome 加上 */
  run: string;
  note?: string;
}

export interface Guide {
  steps: Step[];
  effect: string[];
}

/** 一律加上單引號的 shell 參數 */
export const lit = (v: string): string => `'${v.replaceAll("'", "'\\''")}'`;
/** shell 參數：只有不會被解讀的字元時不加引號 */
export const arg = (v: string): string => (/^[A-Za-z0-9_@%+:,./-]+$/.test(v) ? v : lit(v));

/** 資料目錄不是預設的 `~/.uran` 時指定它，免得改到另一份設定 */
export const withHome = (run: string, home: string | null): string => (home === null ? run : `URAN_HOME=${arg(home)} ${run}`);

const START: Step = { run: "uran start" };
const RESTART = "要重啟 uran，之後重新登入";

/** 在 `config.get` 而不能在 Web 改的設定；`v` 為目前的值 */
const CONFIG: Record<string, { own: boolean; guide: (v: string) => Guide }> = {
  "web.enabled": {
    own: true,
    guide: (v) =>
      v === "true"
        ? { steps: [{ run: "uran config set web.enabled false" }, START], effect: ["這個網頁會關掉，只能在終端機再打開"] }
        : { steps: [{ run: "uran web passwd" }, { run: "uran config set web.enabled true --yes" }, START], effect: ["會開放網頁，只有同一台電腦打得開"] },
  },
  "web.port": {
    own: true,
    guide: (v) => ({ steps: [{ run: `uran config set web.port ${arg(v)} --yes`, note: `把 ${v} 換成新的 port` }, START], effect: [RESTART, "網址會改變，書籤與已安裝的 App 要重新加入"] }),
  },
  "web.hostname": {
    own: true,
    guide: (v) => ({ steps: [{ run: `uran config set web.hostname ${arg(v)} --yes`, note: `把 ${v} 換成新的網域` }, START], effect: [RESTART, "不是 localhost 結尾的網域，要先設定憑證，否則網頁打不開"] }),
  },
  "web.user": {
    own: true,
    guide: (v) => ({ steps: [{ run: `uran config set web.user ${arg(v)}`, note: `把 ${v} 換成新的帳號` }, START], effect: [RESTART] }),
  },
  "agent.apt_packages": {
    own: false,
    guide: (v) => {
      const list = v.split(/\s+/).filter((x) => x !== "");
      return {
        steps: [{ run: `uran config set agent.apt_packages ${lit(list.length > 0 ? list.join(" ") : "ffmpeg")} --yes`, note: list.length > 0 ? "引號內是完整的清單，以空白分隔；沒寫的會移除" : "把 ffmpeg 換成要裝的套件，多個以空白分隔" }, START],
        effect: ["套件的安裝腳本會以 root 執行，只裝信任的", "會重建 Agent 的 image，約需幾分鐘；開著的 session 結束後才換上"],
      };
    },
  },
};

/** 沒有寫指令時為 null。`own`：每台自己的設定；不是時跟著別台的要到被跟著的那台改 */
export function configGuide(key: string, value: string | boolean): (Guide & { own: boolean }) | null {
  const g = Object.prototype.hasOwnProperty.call(CONFIG, key) ? CONFIG[key]! : null;
  return g === null ? null : { own: g.own, ...g.guide(String(value)) };
}

/** 填好後要在終端機確認的設定 */
export const confirmGuide = (key: string): Guide => ({
  steps: [{ run: "uran confirm", note: "列出舊值與新值，輸入 yes 才套用" }],
  effect: key === "workspace" ? ["舊資料不會搬過去", "有開著的 session 時不能套用"] : ["bot token 會刪除，要重新設定"],
});

export const PASSWORD: Guide = { steps: [{ run: "uran web passwd" }, START], effect: ["所有瀏覽器都會登出"] };
export const CERT: Guide = { steps: [{ run: "uran web cert cert.pem key.pem", note: "換成你的憑證與私鑰檔" }, START], effect: ["憑證要涵蓋上面的網域，否則網頁打不開"] };
export const DB_URL: Guide = { steps: [{ run: "uran db url" }], effect: ["印出的網址含密碼，不要貼給別人"] };
export const secretUnset = (name: string): Guide => ({ steps: [{ run: `uran secret unset ${arg(name)}` }, START], effect: ["刪除後救不回來，要用時再重新填入"] });

// ---------------------------------------------------------------- 主機連線

type Host = AccessView["hosts"][number];

export const hostAdd = (me: string): Guide => ({
  steps: [{ run: "uran host add vm me@192.168.1.20", note: "換成要加入的電腦的名稱、帳號與位址，再照印出的步驟做" }],
  effect: ["要加入的電腦要裝相同版本的 uran，並開啟 SSH", "它的檔案、容器與 Secret 都留在原處", `它的設定預設會換成 ${me} 的；印出的指令拿掉 --follow 就不會換`],
});

export const hostRemove = (h: Host): Guide => ({
  steps: [{ run: `uran host remove ${arg(h.name)}` }],
  effect: [`這裡不再顯示 ${h.name} 的內容；檔案與紀錄留在 ${h.name}`, `再到 ${h.name} 刪掉 ~/.ssh/authorized_keys 結尾是 uran-host 的那一行`],
});

/** 那台的主對話可以指揮這台的哪些 Agent */
export function hostDirect(h: Host): Guide {
  const to = h.directs.includes("*") ? "--all" : (h.directs.length > 0 ? h.directs : ["main"]).map((a) => `--agent ${arg(a)}`).join(" ");
  const steps: Step[] = [{ run: `uran host direct ${arg(h.name)} ${to}`, note: h.directs.length > 0 ? "列出全部要開放的 Agent，沒寫的會收回；多個時重複 --agent" : "把 main 換成要開放的 Agent；多個時重複 --agent" }];
  if (h.directs.length > 0) steps.push({ run: `uran host direct ${arg(h.name)} --stop`, note: "全部收回" });
  return { steps, effect: [`${h.name} 被入侵時，也能指揮開放的 Agent`] };
}

/** 那台的對外網路由這台提供 (`me`) */
export const hostEgress = (name: string, on: boolean, me: string): Guide =>
  on
    ? { steps: [{ run: `uran host egress ${arg(name)} --off` }, { run: "uran start" }], effect: [`${name} 改回自己連出去`] }
    : {
        steps: [{ run: `uran host egress ${arg(name)} --on` }, { run: "uran start" }],
        effect: [`${name} 的 Agent、套件與 connector 都從 ${me} 連出去，只能連 ${me} 白名單有的，包括公司內網`, `${me} 關機或休眠時，${name} 連不出去`, `${name} 建置 image 仍自己下載，所以它不能完全沒有網路`],
      };

/** 在 `there` 執行：它的設定跟不跟著這台 (`key` 為這台連過去用的公鑰) */
export const hostFollow = (key: string, there: string, on: boolean, me: string): Guide => ({
  steps: [{ run: `uran host allow ${lit(key)}${on ? " --follow" : ""}` }],
  effect: on ? [`${there} 的設定會換成 ${me} 的，之後在 ${me} 改`, "Secret 與 SSH key 不會複製"] : [`${there} 目前的設定留著，之後在 ${there} 改`],
});

/** 不知道公鑰時：先到被跟著的那台取得 */
export const followKey = (me: string): Guide => ({ steps: [{ run: "uran host list" }], effect: [`把印出的 uran host allow 那一行，拿到 ${me} 執行`, `${me} 目前的設定留著，之後在 ${me} 改`] });

export const allowStop = (me: string): Guide => ({
  steps: [{ run: "uran host allow --stop" }],
  effect: ["所有連進來的電腦都會斷線，也不再跟著別台的設定", `要再到 ${me} 的終端機才能重新允許`],
});
export const allow = (me: string): Guide => ({
  steps: [{ run: "uran host allow 'ssh-ed25519 AAAA uran-host-vm'", note: "換成另一台電腦執行 uran host add 後印出的整行指令" }],
  effect: [`連進來的電腦能用 ${me} 的 Agent，也能代你核准，包括 push`, `指令有 --follow 時，${me} 的設定會換成那台電腦的`],
});
export const hostName = (key: string | null, me: string): Guide => ({
  steps: [{ run: `uran host allow ${lit(key ?? "ssh-ed25519 AAAA uran-host-vm")} --name laptop`, note: key === null ? "引號內換成要取名的電腦的公鑰 (在它的終端機執行 uran host list)，laptop 換成名稱" : "把 laptop 換成名稱" }],
  effect: [`${me} 的 Agent 能以「名稱:Agent」指揮它開放的 Agent`],
});
