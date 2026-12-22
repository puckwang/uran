import { useCallback, useEffect, useState } from "react";
import { loadSession, logout, setUnauthorizedHandler } from "./api/client";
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
import { Login } from "./pages/Login";
import { Overview } from "./pages/Overview";
import { Settings } from "./pages/Settings";
import { System } from "./pages/System";
import { Tasks } from "./pages/Tasks";
import { Usage } from "./pages/Usage";

type Auth = { state: "loading" } | { state: "out" } | { state: "in"; user: string } | { state: "error" };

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

  useEffect(() => {
    setUnauthorizedHandler(() => {
      clearChatCache();
      setAuth({ state: "out" });
    });
    check();
  }, [check]);

  const onLogout = useCallback(
    () =>
      logout()
        .catch(() => undefined)
        .finally(() => {
          clearChatCache();
          setAuth({ state: "out" });
        }),
    [],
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
      return <Login onLogin={(user) => setAuth({ state: "in", user })} />;
    case "in":
      return (
        <OverviewProvider>
          <Shell route={route} user={auth.user} onLogout={onLogout}>
            <PageFor key={gen} route={route} />
          </Shell>
          <LeaveGuard />
          <Announcer />
          <TipLayer />
        </OverviewProvider>
      );
  }
}
