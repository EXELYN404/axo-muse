import { Plus } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import type { ModeId, Session } from "../shared/types";
import { BottomNav, TABS, type TabId } from "./components/BottomNav";
import { HistoryDrawer } from "./components/HistoryDrawer";
import { CompanionAvatar } from "./components/Mascot";
import { api } from "./lib/api";
import { deleteSession, listSessions } from "./lib/history";
import { axoPresence, usePresence } from "./lib/presence";
import { applyTheme, readSettings, writeSettings, type Settings } from "./lib/settings";
import { AboutPage } from "./pages/AboutPage";
import { BrowserPage } from "./pages/BrowserPage";
import { ChatPage } from "./pages/ChatPage";
import { GoalsPage } from "./pages/GoalsPage";
import { ProjectsPage } from "./pages/ProjectsPage";
import { SettingsPage } from "./pages/SettingsPage";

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
  const [chatEmpty, setChatEmpty] = useState(true);
  const presence = usePresence();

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
    axoPresence.setTheme(settings.theme);
  }, [settings.theme]);

  useEffect(() => {
    axoPresence.reset();
  }, []);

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

  // A tap on the floating overlay opens the quick chat panel.
  useEffect(() => {
    const onOpenChat = () => {
      setAbout(false);
      setDrawer(false);
      go("chat");
    };
    window.addEventListener("axo-open-chat", onOpenChat);
    return () => window.removeEventListener("axo-open-chat", onOpenChat);
  }, [go]);

  const patchSettings = useCallback((patch: Partial<Settings>) => {
    setSettings((current) => ({ ...current, ...patch }));
  }, []);

  const startNewChat = useCallback(() => {
    setSessionId(null);
    setSeed(null);
    setChatEmpty(true);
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
      setChatEmpty(true);
      setChatKey((key) => key + 1);
      go("chat");
    },
    [go],
  );

  const chatVisible = tab === "chat" && !about;
  // One mascot at a time: the empty Chat screen shows the large mascot in the
  // middle and no header pill at all; an active thread shows only the small
  // header mascot, drawn at work while a reply streams.
  const showHeaderMascot = !chatVisible || !chatEmpty;
  const mascotWorking = presence.state !== "idle";

  return (
    <div
      className="companion-shell muse-shell axo-app"
      data-working={mascotWorking ? "true" : undefined}
    >
      <main className={`companion-main axo-main ${chatVisible ? "chat-page" : "content-page"}`}>
        <header className="companion-header axo-header">
          <button
            type="button"
            className="glass-button header-left"
            aria-label="Open chat history"
            onClick={() => setDrawer(true)}
          >
            <svg width="24" height="24" viewBox="0 0 24 24" aria-hidden="true">
              <path
                d="M3 8h18M3 16h18"
                stroke="currentColor"
                strokeWidth="1.5"
                strokeLinecap="round"
              />
            </svg>
          </button>
          {showHeaderMascot ? (
            <button
              type="button"
              className="companion-status"
              data-working={mascotWorking ? "true" : undefined}
              aria-label={
                mascotWorking && presence.label
                  ? `Axo status: ${presence.label}`
                  : "About Axo by Exelyn Research"
              }
              onClick={() => setAbout(true)}
            >
              <CompanionAvatar alive working={mascotWorking} />
              <span className="companion-name">
                <span className="companion-name-text">Axo</span>
                {mascotWorking && presence.label ? (
                  <span
                    key={presence.label}
                    className={`companion-subtitle${presence.attention ? " attention" : ""}`}
                    role="status"
                    aria-live="polite"
                  >
                    {presence.label}
                  </span>
                ) : null}
              </span>
            </button>
          ) : null}
          {chatVisible ? (
            <button
              type="button"
              className="glass-button header-right"
              aria-label="New chat"
              onClick={startNewChat}
            >
              <Plus size={20} strokeWidth={2} />
            </button>
          ) : null}
        </header>

        {about ? (
          <div className="axo-scroll companion-content">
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
            onSessionChange={setSessionId}
            onSessionsChanged={() => void refreshSessions()}
            onEmptyChange={setChatEmpty}
          />
        ) : (
          <div className="axo-scroll companion-content">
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
