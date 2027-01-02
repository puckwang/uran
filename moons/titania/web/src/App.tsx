import { Fragment, useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { clearSignedOutNote, notifySignedOut } from "./lib/notify";
import { loadSession, logout, setUnauthorizedHandler } from "./api/client";
import { onOtherAuth, tellAuth } from "./lib/authChannel";
import { clearChatDrafts, draftOwner, dropStash, setDraftOwner } from "./lib/chatDrafts";
import { resumeStream } from "./lib/stream";
import { signedBackIn } from "./lib/session";
import { discardUnsaved, dropSecrets, unsavedCount } from "./lib/unsaved";
import { clearChatCache } from "./lib/useChat";
import { Announcer } from "./components/Announcer";
import { KeyWarningDialog } from "./components/KeyWarningDialog";
import { Waiting } from "./components/Orbit";
import { OverviewProvider } from "./components/OverviewContext";
import { FeatureGate, FeaturesProvider } from "./components/FeatureGate";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { LeaveGuard } from "./components/LeaveGuard";
import { VIEW_ONLY } from "./components/HostBar";
import { PAGE_NAMES, Shell } from "./components/Shell";
import { TipLayer } from "./components/TipLayer";
import { clearHostData, HostsProvider, PageScope, pageScope, usePick, ReadOnlyScope, useCanConfigure } from "./lib/hosts";
import { useRoute, type Route } from "./lib/router";
import { AgentPage, Agents } from "./pages/Agents";
import { RemoteChatPage } from "./pages/RemoteChat";
import { Approvals } from "./pages/Approvals";
import { ClaudeFilePage } from "./pages/ClaudeSettings";
import { Artifacts } from "./pages/Artifacts";
import { Audit } from "./pages/Audit";
import { Chats } from "./pages/Chats";
import { EnvironmentPage, Environments } from "./pages/Environments";
import { Flows } from "./pages/Flows";
import { Lobby } from "./pages/Lobby";
import { GitLab } from "./pages/GitLab";
import { Login, Relogin } from "./pages/Login";
import { Overview } from "./pages/Overview";
import { Schedules } from "./pages/Schedules";
import { Settings } from "./pages/Settings";
import { System } from "./pages/System";
import { Tasks } from "./pages/Tasks";
import { Usage } from "./pages/Usage";

/**
 * held：session 到期時有未儲存的修改，頁面留在記憶體 (不顯示)，同一個帳號重新登入後接著編輯。
 * dropped：到期時清掉了輸入中的秘密 (Secret、憑證)
 */
type Auth = { state: "loading" } | { state: "out"; dropped?: boolean } | { state: "in"; user: string } | { state: "held"; user: string; dropped: boolean } | { state: "error" };

/** 頁面屬於哪一台主機；換一台時重新掛載 (另一台的同名 Agent、同編號的項目不沿用畫面上的狀態) */
function PageFor({ route }: { route: Route }) {
  const [pick] = usePick();
  const { host, solo } = pageScope(route, pick);
  return (
    <PageScope key={`${host ?? ""}${solo ? "." : ""}`} host={host} solo={solo}>
      {host === null ? (
        <Gated route={route} />
      ) : (
        <OverviewProvider>
          <FeaturesProvider at={featuresAt(route)}>
            <Gated route={route} />
          </FeaturesProvider>
        </OverviewProvider>
      )}
    </PageScope>
  );
}

/** 換到這裡時重讀功能的開關 */
const featuresAt = (route: Route): string => (route.page === "settings" ? route.section : route.page);

/** 那一台的功能關著時不顯示頁面 */
function Gated({ route }: { route: Route }) {
  return (
    <FeatureGate page={route.page} title={PAGE_NAMES[route.page] ?? ""}>
      <SettingsScope route={route}>
        <PageIn route={route} />
      </SettingsScope>
    </FeatureGate>
  );
}

/** 設定頁：其他主機的，或這台的設定跟著別台時只能看 */
function SettingsScope({ route, children }: { route: Route; children: ReactNode }) {
  const can = useCanConfigure();
  return <ReadOnlyScope on={VIEW_ONLY.has(route.page) && !can}>{children}</ReadOnlyScope>;
}

function PageIn({ route }: { route: Route }) {
  switch (route.page) {
    case "overview":
      return <Overview task={route.task ?? null} taskHost={route.host ?? null} />;
    case "agents":
      return <Agents />;
    case "agent":
      return <AgentPage key={route.name} name={route.name} section={route.section} usage={route.usage} q={route.q} from={route} />;
    case "remoteChat":
      return <RemoteChatPage key={route.id} name={route.name} id={route.id} />;
    case "chats":
      return <Chats id={route.id} side={route.side ?? null} at={route.at ?? null} filter={route.filter} from={route} />;
    case "newChat":
      return <Chats id={null} compose={{ agent: route.agent }} />;
    case "environments":
      return <Environments />;
    case "environment":
      return <EnvironmentPage key={route.name ?? "_new"} name={route.name} section={route.section} />;
    case "tasks":
      return <Tasks id={route.id} taskHost={route.host ?? null} filter={route.filter} />;
    case "flows":
      return <Flows open={route.open} status={route.status} section={route.section} from={route} />;
    case "lobby":
      return <Lobby closed={route.closed ?? false} side={route.side ?? null} />;
    case "schedules":
      return <Schedules />;
    case "artifacts":
      return <Artifacts />;
    case "approvals":
      return <Approvals filter={route.filter} />;
    case "system":
      return <System map={route.map} />;
    case "usage":
      return <Usage filter={route.filter} from={route} />;
    case "audit":
      return <Audit route={route} />;
    case "settings":
      return <Settings section={route.section} seek={route.key} from={route} />;
    case "claudeFile":
      return <ClaudeFilePage key={route.file} file={route.file} />;
    case "gitlab":
      return <GitLab query={route.query} />;
  }
}

export function App() {
  const { route, gen } = useRoute();
  const [auth, setAuth] = useState<Auth>({ state: "loading" });

  const check = useCallback(() => {
    loadSession()
      .then((s) => {
        // 重新載入時讀回的草稿屬於別的帳號：不留
        if (s && s.user !== draftOwner()) clearChatDrafts();
        setAuth(s ? { state: "in", user: s.user } : { state: "out" });
      })
      .catch(() => setAuth({ state: "error" }));
  }, []);

  if (auth.state === "in") setDraftOwner(auth.user);
  const now = useRef(auth.state);
  now.current = auth.state;
  /** session 到期時焦點所在的元素：重新登入後還原 */
  const focused = useRef<HTMLElement | null>(null);

  /** 登出：不留下任何草稿 */
  const signedOut = useCallback(() => {
    setDraftOwner(null);
    dropStash();
    clearChatCache();
    clearHostData();
    clearChatDrafts();
    discardUnsaved();
    setAuth({ state: "out" });
  }, []);

  /** 登入後 (這個分頁，或另一個分頁) 進入或恢復頁面 */
  const enter = useCallback((user: string) => {
    // 換了帳號：前一個帳號的草稿不留 (頁面以帳號為 key，跟著重新掛載)
    if (user !== draftOwner()) {
      clearChatDrafts();
      discardUnsaved();
    }
    setAuth({ state: "in", user });
    resumeStream();
    signedBackIn();
    clearSignedOutNote();
  }, []);

  useEffect(() => {
    // session 到期：秘密類的輸入立即清掉，只留草稿；有未儲存的修改時頁面也留著，但不顯示
    setUnauthorizedHandler(() => {
      clearChatCache();
      clearHostData();
      if (now.current === "in") notifySignedOut();
      if (now.current === "in") focused.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      const dropped = dropSecrets();
      const keep = unsavedCount() > 0;
      // 頁面不留時也放掉焦點所在的元素：它若是 Secret 的輸入框，值會跟著留在記憶體
      if (!keep) focused.current = null;
      setAuth((a) => {
        const lost = dropped || ((a.state === "out" || a.state === "held") && a.dropped === true);
        return (a.state === "in" || a.state === "held") && keep ? { state: "held", user: a.user, dropped: lost } : { state: "out", dropped: lost };
      });
    });
    check();
    return onOtherAuth((news) => {
      if (news === "logout") return signedOut();
      // 另一個分頁登入了：停在登入框的分頁確認是同一個帳號後恢復 (換了帳號時留在登入框，草稿不動)
      if (now.current !== "out" && now.current !== "held") return;
      loadSession()
        .then((s) => {
          if (s && (now.current === "out" || now.current === "held") && (draftOwner() === null || draftOwner() === s.user)) enter(s.user);
        })
        .catch(() => undefined);
    });
  }, [check, signedOut, enter]);

  const onLogin = useCallback(
    (user: string) => {
      tellAuth("login");
      enter(user);
    },
    [enter],
  );

  // 恢復頁面後焦點回到原本的欄位 (開著的確認框由瀏覽器擋住，不會被搶走)
  useEffect(() => {
    if (auth.state !== "in") return;
    const el = focused.current;
    focused.current = null;
    if (el?.isConnected) el.focus({ preventScroll: true });
  }, [auth.state]);

  const onLogout = useCallback(
    () =>
      logout()
        .catch(() => undefined)
        .finally(() => {
          tellAuth("logout");
          signedOut();
        }),
    [signedOut],
  );

  switch (auth.state) {
    case "loading":
      return (
        <div className="boot" aria-busy="true">
          <Waiting text="載入中" />
        </div>
      );
    case "error":
      return (
        <div className="boot">
          <p>無法連線</p>
          <button type="button" className="btn" onClick={check}>
            重試
          </button>
        </div>
      );
    case "out":
      return <Login note={auth.dropped ? "登入已到期，輸入中的 Secret 與憑證已清除。" : undefined} onLogin={onLogin} />;
    case "in":
    case "held": {
      const held = auth.state === "held";
      return (
        <Fragment key={auth.user}>
          <div className={held ? "app-held" : "app-shown"}>
            <HostsProvider>
            <OverviewProvider>
            <FeaturesProvider at={featuresAt(route)}>
              <Shell route={route} user={auth.user} onLogout={onLogout}>
                <ErrorBoundary resetKey={route}>
                  <PageFor key={gen} route={route} />
                </ErrorBoundary>
              </Shell>
              <LeaveGuard paused={held} />
              <Announcer />
              <KeyWarningDialog page={route} />
              <TipLayer />
            </FeaturesProvider>
            </OverviewProvider>
            </HostsProvider>
          </div>
          {auth.state === "held" && <Relogin user={auth.user} dropped={auth.dropped} onLogin={onLogin} />}
        </Fragment>
      );
    }
  }
}
