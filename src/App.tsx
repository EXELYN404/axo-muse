import { Plus } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import type { ModeId, Session } from "../shared/types";
import { BottomNav, TABS, type TabId } from "./components/BottomNav";
import { HistoryDrawer } from "./components/HistoryDrawer";
import { CompanionAvatar } from "./components/Mascot";
import { ActiveCallScreen, FloatingCallPill, IncomingCallScreen } from "./components/VoiceCall";
import type { CallingState } from "./components/mascot/AxoCallingMascot";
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
  const [callState, setCallState] = useState<"idle" | "incoming" | "active" | "minimized">("idle");
  const [callReason, setCallReason] = useState("Pengingat Jadwal");
  const [callTitle, setCallTitle] = useState("");
  const [mascotState, setMascotState] = useState<CallingState>("ringing");
  const [callDuration, setCallDuration] = useState(0);
  const [callSubtitle] = useState("");
  const [muted, setMuted] = useState(false);
  const [speaker, setSpeaker] = useState(false);
  const [subtitlesEnabled, setSubtitlesEnabled] = useState(true);
  const presence = usePresence();

  useEffect(() => {
    if (callState !== "active") return;
    const timer = window.setInterval(() => setCallDuration((d) => d + 1), 1000);
    return () => window.clearInterval(timer);
  }, [callState]);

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
            <div className="header-actions">
              <button
                type="button"
                className="glass-button header-phone"
                aria-label="Start voice call"
                onClick={() => {
                  setCallReason("Panggilan dari Axo");
                  setCallTitle("");
                  setCallState("incoming");
                  setMascotState("ringing");
                  setCallDuration(0);
                }}
              >
                <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
                  <path d="M22 16.92v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.5 19.5 0 0 1-6-6 19.79 19.79 0 0 1-3.07-8.67A2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72c.127.96.361 1.903.7 2.81a2 2 0 0 1-.45 2.11L8.09 9.91a16 16 0 0 0 6 6l1.27-1.27a2 2 0 0 1 2.11-.45c.907.339 1.85.573 2.81.7A2 2 0 0 1 22 16.92z" />
                </svg>
              </button>
              <button
                type="button"
                className="glass-button header-right"
                aria-label="New chat"
                onClick={startNewChat}
              >
                <Plus size={20} strokeWidth={2} />
              </button>
            </div>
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

      {callState === "incoming" ? (
        <IncomingCallScreen
          reason={callReason}
          title={callTitle}
          onAccept={() => {
            setCallState("active");
            setMascotState("speaking");
          }}
          onReject={() => setCallState("idle")}
          onSnooze={() => setCallState("idle")}
        />
      ) : null}
      {callState === "active" ? (
        <ActiveCallScreen
          state={mascotState}
          duration={callDuration}
          subtitle={callSubtitle}
          muted={muted}
          speaker={speaker}
          subtitlesEnabled={subtitlesEnabled}
          onMute={() => setMuted((v) => !v)}
          onSpeaker={() => setSpeaker((v) => !v)}
          onSubtitle={() => setSubtitlesEnabled((v) => !v)}
          onHangup={() => setCallState("idle")}
          onMinimize={() => setCallState("minimized")}
        />
      ) : null}
      {callState === "minimized" ? (
        <FloatingCallPill
          duration={callDuration}
          onClick={() => setCallState("active")}
        />
      ) : null}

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
