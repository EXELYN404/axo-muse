import { ArrowUpRight, PanelLeft, Plus } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import type {
  ApprovalRequest,
  ChatMessage,
  ModeId,
  Session,
  ToolEvent,
} from "../../shared/types";
import { Composer } from "../components/Composer";
import { MascotHome } from "../components/Mascot";
import { MessageList } from "../components/MessageList";
import { api } from "../lib/api";
import {
  createSession,
  listMessages,
  listSessions,
  newMessage,
  saveMessage,
  titleFor,
  updateSession,
} from "../lib/history";
import { appendDelta, readSSE } from "../lib/stream";
import type { Settings } from "../lib/settings";

const SUGGESTIONS = [
  "Summarize my priorities this week and suggest the next three steps",
  "Draft a one-page brief from my notes on the new release",
  "Explain a tricky bug and how you would fix it",
];

function greeting() {
  const hour = new Date().getHours();
  if (hour < 5) return "Still up?";
  if (hour < 12) return "Good morning";
  if (hour < 18) return "Good afternoon";
  return "Good evening";
}

export function ChatPage({
  settings,
  mode,
  onModeChange,
  initialSessionId,
  composeSeed,
  onComposeSeed,
  onOpenHistory,
  onSessionsChanged,
}: {
  settings: Settings;
  mode: ModeId;
  onModeChange: (mode: ModeId) => void;
  initialSessionId: string | null;
  composeSeed: string | null;
  onComposeSeed: () => void;
  onOpenHistory: () => void;
  onSessionsChanged: () => void;
}) {
  const [session, setSession] = useState<Session | null>(null);
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [input, setInput] = useState("");
  const [streaming, setStreaming] = useState(false);
  const [seedKey, setSeedKey] = useState(0);
  const appliedSeed = useRef<string | null>(null);
  const [engine, setEngine] = useState<"ready" | "offline" | "checking">("checking");
  const scroller = useRef<HTMLDivElement>(null);
  const abort = useRef<AbortController | null>(null);
  const streamingId = useRef<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    const check = async () => {
      try {
        const health = await api.health();
        if (!cancelled) setEngine(health.ok ? "ready" : "offline");
      } catch {
        if (!cancelled) setEngine("offline");
      }
    };
    void check();
    const timer = window.setInterval(check, 20000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, []);

  useEffect(() => {
    if (!initialSessionId) return;
    let cancelled = false;
    void (async () => {
      const all = await listSessions();
      const found = all.find((item) => item.id === initialSessionId);
      if (!found || cancelled) return;
      const loaded = await listMessages(found.id);
      if (cancelled) return;
      setSession(found);
      setMessages(loaded);
      onModeChange(found.mode);
    })();
    return () => {
      cancelled = true;
    };
  }, [initialSessionId, onModeChange]);

  useEffect(() => {
    if (!composeSeed || appliedSeed.current === composeSeed) return;
    appliedSeed.current = composeSeed;
    setInput((current) => (current ? `${current}\n\n${composeSeed}` : composeSeed));
    setSeedKey((key) => key + 1);
    onComposeSeed();
  }, [composeSeed, onComposeSeed]);

  useEffect(() => {
    const node = scroller.current;
    if (!node) return;
    node.scrollTo({ top: node.scrollHeight, behavior: streaming ? "auto" : "smooth" });
  }, [messages, streaming]);

  const patchMessage = useCallback(
    (id: string, patch: Partial<ChatMessage>) => {
      setMessages((current) =>
        current.map((message) =>
          message.id === id ? { ...message, ...patch } : message,
        ),
      );
    },
    [],
  );

  const stop = useCallback(() => {
    abort.current?.abort();
    abort.current = null;
    setStreaming(false);
    const id = streamingId.current;
    if (id) {
      setMessages((current) => {
        const found = current.find((message) => message.id === id);
        if (found && !found.content) {
          return current.map((message) =>
            message.id === id
              ? { ...message, streaming: false, error: "Stopped before Axo replied." }
              : message,
          );
        }
        return current.map((message) =>
          message.id === id ? { ...message, streaming: false } : message,
        );
      });
    }
  }, []);

  const send = useCallback(
    async (raw?: string) => {
      const text = (raw ?? input).trim();
      if (!text || streaming) return;
      setInput("");

      let current = session;
      if (!current) {
        current = await createSession(mode, titleFor(text));
        setSession(current);
      }
      const userMessage = newMessage(current.id, "user", mode, text);
      const assistantMessage = {
        ...newMessage(current.id, "assistant", mode, ""),
        streaming: true,
      };
      const history = [...messages, userMessage].map((message) => ({
        role: message.role,
        content: message.content,
      }));
      setMessages((existing) => [...existing, userMessage, assistantMessage]);
      streamingId.current = assistantMessage.id;
      setStreaming(true);
      await saveMessage(userMessage);

      const controller = new AbortController();
      abort.current = controller;
      let content = "";
      let provider: string | undefined;
      let model: string | undefined;
      const tools: ToolEvent[] = [];
      let approval: ApprovalRequest | undefined;
      const artifacts: ChatMessage["artifacts"] = [];
      let failure: string | undefined;

      try {
        const response = await api.openChat(
          {
            session_id: current.id,
            mode,
            execution: settings.execution,
            strategy: settings.strategy,
            messages: history,
          },
          controller.signal,
        );
        if (!response.ok) {
          failure =
            response.status === 0
              ? "Axo engine is unreachable."
              : `Axo engine returned ${response.status}.`;
        } else {
          for await (const event of readSSE(response, controller.signal)) {
            if (event.event === "meta") {
              const meta = JSON.parse(event.data) as {
                provider?: string;
                model?: string;
              };
              provider = meta.provider;
              model = meta.model;
              patchMessage(assistantMessage.id, { provider, model });
            } else if (event.event === "delta") {
              const delta = JSON.parse(event.data) as { text?: string };
              content = appendDelta(content, delta.text ?? "");
              patchMessage(assistantMessage.id, { content });
            } else if (event.event === "tool") {
              const tool = JSON.parse(event.data) as ToolEvent;
              const index = tools.findIndex((item) => item.id === tool.id);
              if (index >= 0) tools[index] = tool;
              else tools.push(tool);
              patchMessage(assistantMessage.id, { tools: [...tools] });
            } else if (event.event === "approval") {
              approval = JSON.parse(event.data) as ApprovalRequest;
              patchMessage(assistantMessage.id, { approval });
            } else if (event.event === "artifact") {
              artifacts.push(JSON.parse(event.data) as NonNullable<ChatMessage["artifacts"]>[number]);
              patchMessage(assistantMessage.id, { artifacts: [...artifacts] });
            } else if (event.event === "error") {
              const detail = JSON.parse(event.data) as { message?: string };
              failure = detail.message ?? "Axo could not finish that reply.";
            }
          }
        }
      } catch (error) {
        if ((error as Error).name !== "AbortError") {
          failure =
            (error as Error).message === "Failed to fetch"
              ? "Axo engine is unreachable."
              : (error as Error).message;
        }
      } finally {
        abort.current = null;
        setStreaming(false);
        streamingId.current = null;
        const finished: ChatMessage = {
          ...assistantMessage,
          content,
          streaming: false,
          provider,
          model,
          tools: tools.length ? tools : undefined,
          approval,
          artifacts: artifacts.length ? artifacts : undefined,
          error: failure,
        };
        setMessages((existing) =>
          existing.map((message) =>
            message.id === assistantMessage.id ? finished : message,
          ),
        );
        if (finished.content || finished.error) await saveMessage(finished);
        await updateSession(current.id, {
          title:
            current.title === "New conversation" && history[0]
              ? titleFor(history[0].content)
              : current.title,
          mode,
          preview: (finished.content || text).replace(/\s+/g, " ").slice(0, 90),
          messageCount: history.length + (finished.content ? 1 : 0),
        });
        onSessionsChanged();
      }
    },
    [
      input,
      messages,
      mode,
      patchMessage,
      onSessionsChanged,
      session,
      settings.execution,
      settings.strategy,
      streaming,
    ],
  );

  const startNew = useCallback(() => {
    stop();
    setSession(null);
    setMessages([]);
    setInput("");
  }, [stop]);

  const decide = useCallback(
    async (id: string, approve: boolean) => {
      let result: { status: string; frame?: string } | null = null;
      try {
        result = await api.approve(id, approve);
      } catch {
        result = null;
      }
      setMessages((current) =>
        current.map((message) =>
          message.approval?.id === id
            ? {
                ...message,
                approval: {
                  ...message.approval,
                  status:
                    result?.status === "approved"
                      ? "approved"
                      : result?.status === "denied"
                        ? "denied"
                        : approve
                          ? "approved"
                          : "denied",
                },
                artifacts: result?.frame
                  ? [
                      ...(message.artifacts ?? []),
                      {
                        path: "",
                        title: "Workspace preview",
                        kind: "html",
                        frame: result.frame,
                      },
                    ]
                  : message.artifacts,
              }
            : message,
        ),
      );
    },
    [],
  );

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "n") {
        event.preventDefault();
        startNew();
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [startNew]);

  const empty = messages.length === 0;

  return (
    <section className="axo-chat">
      <div className="axo-chat-scroll axo-scroll" ref={scroller}>
        {empty ? (
          <>
            <MascotHome greeting={greeting()} />
            <div className="axo-suggestions">
              {SUGGESTIONS.map((suggestion) => (
                <button
                  key={suggestion}
                  type="button"
                  className="axo-suggestion"
                  onClick={() => void send(suggestion)}
                >
                  <span>{suggestion}</span>
                  <ArrowUpRight size={14} strokeWidth={1.8} />
                </button>
              ))}
            </div>
          </>
        ) : (
          <MessageList messages={messages} onDecide={decide} />
        )}
      </div>
      <Composer
        mode={mode}
        onModeChange={onModeChange}
        value={input}
        onValueChange={setInput}
        onSend={() => void send()}
        onStop={stop}
        streaming={streaming}
        prefillKey={seedKey}
      />
      {empty ? (
        <div className="axo-chat-hint">
          <button type="button" onClick={onOpenHistory}>
            <PanelLeft size={13} strokeWidth={1.8} />
            History
          </button>
          <span className="axo-pill axo-pill-live" data-state={engine}>
            {engine === "ready"
              ? "Zero-setup ready"
              : engine === "offline"
                ? "Engine offline"
                : "Connecting"}
          </span>
          <button type="button" onClick={startNew}>
            <Plus size={13} strokeWidth={1.9} />
            New
          </button>
        </div>
      ) : null}
    </section>
  );
}
