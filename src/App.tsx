import { PanelLeft, Plus } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import type { ModeId, Session } from "../shared/types";
import { BottomNav, TABS, type TabId } from "./components/BottomNav";
import { HistoryDrawer } from "./components/HistoryDrawer";
import { AxoMark } from "./components/Mascot";
import { api } from "./lib/api";
import { deleteSession, listSessions } from "./lib/history";
import {
  applyTheme,
  readSettings,
  writeSettings,
  type Settings,
} from "./lib/settings";
import { AboutPage } from "./pages/AboutPage";
import { BrowserPage } from "./pages/BrowserPage";
import { ChatPage } from "./pages/ChatPage";
import { GoalsPage } from "./pages/GoalsPage";
import { ProjectsPage } from "./pages/ProjectsPage";
import { SettingsPage } from "./pages/SettingsPage";

const SUBTITLES: Record<TabId, string> = {
  chat: "Personal agent",
  projects: "Workspace",
  browser: "Live web",
  goals: "Outcomes",
  settings: "Device & engine",
};

function readRoute(): TabId {
  const hash = window.location.hash.replace(/^#\/?/, "");
  return TABS.some((tab) => tab.id === hash) ? (hash as TabId) : "chat";
}

export default function App() {
  const [settings, setSettings] = useState<Settings>(() => readSettings());
  const [tab, setTab] = useState<TabId>(() => readRoute());
  const [about, setAbout] = useState(false);
  const [mode, setMode] = useState<ModeId>("chat");
  const [sessions, setSessions] = useState<Session[]>([]);
  const [drawer, setDrawer] = useState(false);
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [chatKey, setChatKey] = useState(0);
  const [seed, setSeed] = useState<string | null>(null);

  const refreshSessions = useCallback(async () => {
    setSessions(await listSessions());
  }, []);

  useEffect(() => {
    void refreshSessions();
  }, [refreshSessions]);

  useEffect(() => {
    applyTheme(settings.theme);
    writeSettings(settings);
  }, [settings.theme, settings]);

  useEffect(() => {
    void api.setExecution(settings.execution).catch(() => undefined);
    void api.setEngine(settings.engine, settings.strategy).catch(() => undefined);
  }, [settings.execution, settings.engine, settings.strategy]);

  useEffect(() => {
    const onHashChange = () => {
      setTab(readRoute());
      setAbout(false);
    };
    window.addEventListener("hashchange", onHashChange);
    return () => window.removeEventListener("hashchange", onHashChange);
  }, []);

  const go = useCallback((next: TabId) => {
    setTab(next);
    setAbout(false);
    window.history.replaceState(null, "", next === "chat" ? "#" : `#${next}`);
  }, []);

  const patchSettings = useCallback((patch: Partial<Settings>) => {
    setSettings((current) => ({ ...current, ...patch }));
  }, []);

  const startNewChat = useCallback(() => {
    setSessionId(null);
    setSeed(null);
    setChatKey((key) => key + 1);
    setDrawer(false);
    go("chat");
  }, [go]);

  const openSession = useCallback(
    (id: string) => {
      setSessionId(id);
      setChatKey((key) => key + 1);
      setDrawer(false);
      go("chat");
    },
    [go],
  );

  const useInChat = useCallback(
    (text: string) => {
      setSeed(text);
      setSessionId(null);
      setChatKey((key) => key + 1);
      go("chat");
    },
    [go],
  );

  const title = about ? "About" : TABS.find((item) => item.id === tab)?.label ?? "Axo";

  return (
    <div className="axo-app">
      <header className="axo-header">
        <button
          type="button"
          className="axo-icon-btn"
          aria-label="Open chat history"
          onClick={() => setDrawer(true)}
        >
          <PanelLeft size={18} strokeWidth={1.8} />
        </button>
        <span className="axo-mark" aria-hidden="true">
          <AxoMark size={16} />
        </span>
        <div className="axo-header-title">
          <strong>{title}</strong>
          <span>{about ? "Exelyn Research" : SUBTITLES[tab]}</span>
        </div>
        <span className="axo-header-spacer" />
        {tab === "chat" && !about ? (
          <button
            type="button"
            className="axo-icon-btn"
            aria-label="New chat"
            onClick={startNewChat}
          >
            <Plus size={18} strokeWidth={1.9} />
          </button>
        ) : null}
      </header>

      <main className="axo-main">
        {about ? (
          <div className="axo-scroll">
            <AboutPage onBack={() => setAbout(false)} />
          </div>
        ) : tab === "chat" ? (
          <ChatPage
            key={`chat-${chatKey}`}
            settings={settings}
            mode={mode}
            onModeChange={setMode}
            initialSessionId={sessionId}
            composeSeed={seed}
            onComposeSeed={() => setSeed(null)}
            onOpenHistory={() => setDrawer(true)}
            onSessionsChanged={() => void refreshSessions()}
          />
        ) : (
          <div className="axo-scroll">
            {tab === "projects" ? <ProjectsPage /> : null}
            {tab === "browser" ? <BrowserPage onUseInChat={useInChat} /> : null}
            {tab === "goals" ? <GoalsPage /> : null}
            {tab === "settings" ? (
              <SettingsPage
                settings={settings}
                onChange={patchSettings}
                onOpenAbout={() => setAbout(true)}
              />
            ) : null}
          </div>
        )}
      </main>

      <BottomNav tab={about ? "settings" : tab} onSelect={go} />

      <HistoryDrawer
        open={drawer}
        sessions={sessions}
        activeId={sessionId}
        onOpen={() => setDrawer(true)}
        onClose={() => setDrawer(false)}
        onNew={startNewChat}
        onSelect={openSession}
        onDelete={async (id) => {
          await deleteSession(id);
          if (sessionId === id) startNewChat();
          await refreshSessions();
        }}
      />
    </div>
  );
}
