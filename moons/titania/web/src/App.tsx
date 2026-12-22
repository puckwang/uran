import { Fragment, useCallback, useEffect, useRef, useState } from "react";
import { loadSession, logout, setUnauthorizedHandler } from "./api/client";
import { onOtherLogout, tellLogout } from "./lib/authChannel";
import { clearChatDrafts } from "./lib/chatDrafts";
import { resumeStream } from "./lib/stream";
import { discardUnsaved, unsavedCount } from "./lib/unsaved";
import { clearChatCache } from "./lib/useChat";
import { Announcer } from "./components/Announcer";
import { OverviewProvider } from "./components/OverviewContext";
import { LeaveGuard } from "./components/LeaveGuard";
import { Shell } from "./components/Shell";
import { TipLayer } from "./components/TipLayer";
import { useRoute, type Route } from "./lib/router";
import { AgentPage, Agents } from "./pages/Agents";
import { Approvals } from "./pages/Approvals";
import { ClaudeFilePage } from "./pages/ClaudeSettings";
import { Audit } from "./pages/Audit";
import { Chats } from "./pages/Chats";
import { EnvironmentPage, Environments } from "./pages/Environments";
import { GitLab } from "./pages/GitLab";
import { Login, Relogin } from "./pages/Login";
import { Overview } from "./pages/Overview";
import { Settings } from "./pages/Settings";
import { System } from "./pages/System";
import { Tasks } from "./pages/Tasks";
import { Usage } from "./pages/Usage";

/** held：session 到期時有未儲存的修改，頁面留在記憶體 (不顯示)，同一個帳號重新登入後接著編輯 */
type Auth = { state: "loading" } | { state: "out" } | { state: "in" | "held"; user: string } | { state: "error" };

function PageFor({ route }: { route: Route }) {
  switch (route.page) {
    case "overview":
      return <Overview task={route.task ?? null} />;
    case "agents":
      return <Agents />;
    case "agent":
      return <AgentPage key={route.name} name={route.name} section={route.section} />;
    case "chats":
      return <Chats id={route.id} side={route.side ?? null} />;
    case "newChat":
      return <Chats id={null} compose={{ agent: route.agent }} />;
    case "environments":
      return <Environments />;
    case "environment":
      return <EnvironmentPage key={route.name ?? "_new"} name={route.name} />;
    case "tasks":
      return <Tasks id={route.id} filter={route.filter} />;
    case "approvals":
      return <Approvals filter={route.filter} />;
    case "system":
      return <System />;
    case "usage":
      return <Usage />;
    case "audit":
      return <Audit tab={route.tab} q={route.q} />;
    case "settings":
      return <Settings section={route.section} />;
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
      .then((s) => setAuth(s ? { state: "in", user: s.user } : { state: "out" }))
      .catch(() => setAuth({ state: "error" }));
  }, []);

  // 目前記憶體裡的草稿屬於哪個帳號 (登出後為 null)
  const owner = useRef<string | null>(null);
  if (auth.state === "in") owner.current = auth.user;

  /** 登出：不留下任何草稿 */
  const signedOut = useCallback(() => {
    owner.current = null;
    clearChatCache();
    clearChatDrafts();
    discardUnsaved();
    setAuth({ state: "out" });
  }, []);

  useEffect(() => {
    // session 到期：只留草稿；有未儲存的修改時頁面也留著，但不顯示
    setUnauthorizedHandler(() => {
      clearChatCache();
      setAuth((a) => ((a.state === "in" || a.state === "held") && unsavedCount() > 0 ? { state: "held", user: a.user } : { state: "out" }));
    });
    check();
    return onOtherLogout(signedOut);
  }, [check, signedOut]);

  const onLogin = useCallback((user: string) => {
    // 換了帳號：前一個帳號的草稿不留 (頁面以帳號為 key，跟著重新掛載)
    if (user !== owner.current) {
      clearChatDrafts();
      discardUnsaved();
    }
    setAuth({ state: "in", user });
    resumeStream();
  }, []);

  const onLogout = useCallback(
    () =>
      logout()
        .catch(() => undefined)
        .finally(() => {
          tellLogout();
          signedOut();
        }),
    [signedOut],
  );

  switch (auth.state) {
    case "loading":
      return <div className="boot" aria-busy="true" />;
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
      return <Login onLogin={onLogin} />;
    case "in":
    case "held": {
      const held = auth.state === "held";
      return (
        <Fragment key={auth.user}>
          <div className={held ? "app-held" : "app-shown"}>
            <OverviewProvider>
              <Shell route={route} user={auth.user} onLogout={onLogout}>
                <PageFor key={gen} route={route} />
              </Shell>
              <LeaveGuard paused={held} />
              <Announcer />
              <TipLayer />
            </OverviewProvider>
          </div>
          {held && <Relogin user={auth.user} onLogin={onLogin} />}
        </Fragment>
      );
    }
  }
}
