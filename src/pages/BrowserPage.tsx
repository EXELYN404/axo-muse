import {
  ArrowLeft,
  ArrowRight,
  Globe2,
  Lock,
  MessageSquareQuote,
  RotateCw,
  X,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import type { BrowserSession } from "../../shared/types";
import { api } from "../lib/api";

const VIEWPORT = { width: 720, height: 1040 };

const normalize = (raw: string) => {
  const value = raw.trim();
  if (!value) return "";
  if (/^https?:\/\//i.test(value)) return value;
  return `https://${value.replace(/^\/+/, "")}`;
};

export function BrowserPage({
  onUseInChat,
}: {
  onUseInChat: (text: string) => void;
}) {
  const [session, setSession] = useState<BrowserSession | null>(null);
  const [address, setAddress] = useState("https://example.com");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const frameRef = useRef<HTMLDivElement>(null);

  const openUrl = useCallback(async (url: string) => {
    const target = normalize(url);
    if (!target) return;
    setBusy(true);
    setError(null);
    try {
      const opened = await api.browserOpen(target);
      setSession(opened);
      setAddress(opened.url);
      void refresh(opened.id);
    } catch (caught) {
      setError((caught as Error).message);
    } finally {
      setBusy(false);
    }
  }, []);

  const refresh = useCallback(
    async (id: string) => {
      try {
        const next = await api.browserFrame(id, VIEWPORT.width, VIEWPORT.height);
        setSession(next);
        setAddress(next.url);
        setError(null);
      } catch (caught) {
        setError((caught as Error).message);
      }
    },
    [],
  );

  useEffect(() => {
    const id = session?.id;
    if (!id) return;
    const timer = window.setInterval(() => void refresh(id), 15000);
    return () => window.clearInterval(timer);
  }, [session?.id, refresh]);

  const interact = useCallback(
    async (payload: Parameters<typeof api.browserInteract>[1]) => {
      if (!session) return;
      setBusy(true);
      try {
        const next = await api.browserInteract(session.id, payload);
        setSession(next);
        setAddress(next.url);
        setError(null);
      } catch (caught) {
        setError((caught as Error).message);
      } finally {
        setBusy(false);
      }
    },
    [session],
  );

  const onClickFrame = (event: React.MouseEvent<HTMLDivElement>) => {
    if (!session || !frameRef.current) return;
    const rect = frameRef.current.getBoundingClientRect();
    const x = Math.round(((event.clientX - rect.left) / rect.width) * session.width);
    const y = Math.round(((event.clientY - rect.top) / rect.height) * session.height);
    void interact({ action: "click", x, y });
  };

  const onKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (!session) return;
    if (event.key === "Enter" || event.key === "Backspace" || event.key === "Tab") {
      event.preventDefault();
      void interact({ action: "key", key: event.key });
      return;
    }
    if (event.key.length === 1 && !event.metaKey && !event.ctrlKey) {
      void interact({ action: "type", text: event.key });
    }
  };

  return (
    <section className="axo-browser">
      <div className="axo-browser-bar">
        <button
          type="button"
          className="axo-icon-btn"
          aria-label="Back"
          disabled={!session?.can_back}
          onClick={() => void interact({ action: "navigate", url: "__back__" })}
        >
          <ArrowLeft size={17} strokeWidth={1.9} />
        </button>
        <button
          type="button"
          className="axo-icon-btn"
          aria-label="Forward"
          disabled={!session?.can_forward}
          onClick={() => void interact({ action: "navigate", url: "__forward__" })}
        >
          <ArrowRight size={17} strokeWidth={1.9} />
        </button>
        <button
          type="button"
          className="axo-icon-btn"
          aria-label="Reload"
          disabled={!session}
          onClick={() => void interact({ action: "navigate", url: "__reload__" })}
        >
          <RotateCw size={15} strokeWidth={1.9} />
        </button>
        <form
          className="axo-address"
          onSubmit={(event) => {
            event.preventDefault();
            void openUrl(address);
          }}
        >
          <Lock size={12} strokeWidth={2} className="axo-address-lock" />
          <input
            value={address}
            aria-label="Address"
            spellCheck={false}
            onChange={(event) => setAddress(event.target.value)}
            onFocus={(event) => event.target.select()}
          />
        </form>
        <button
          type="button"
          className="axo-icon-btn"
          aria-label="Close page"
          onClick={() => {
            if (session) void api.browserClose(session.id);
            setSession(null);
            setError(null);
          }}
        >
          <X size={16} strokeWidth={1.9} />
        </button>
      </div>

      <div className="axo-browser-viewport">
        {session ? (
          <>
            <div
              className="axo-browser-frame"
              ref={frameRef}
              role="application"
              tabIndex={0}
              aria-label={`Live page: ${session.title || session.url}`}
              onClick={onClickFrame}
              onKeyDown={onKeyDown}
              data-busy={busy}
              style={{
                aspectRatio: `${session.width} / ${session.height}`,
                maxHeight: "60vh",
              }}
            >
              {session.frame ? (
                <img src={session.frame} alt={session.title || session.url} />
              ) : (
                <span className="axo-browser-placeholder">
                  <Globe2 size={22} strokeWidth={1.6} />
                  Rendering…
                </span>
              )}
            </div>
            <div className="axo-browser-caption">
              <span className="axo-pill">{session.title || "Untitled page"}</span>
              <button
                type="button"
                className="axo-use-page"
                onClick={() =>
                  onUseInChat(
                    `Use this page in your answer: ${session.title ? `${session.title} — ` : ""}${session.url}`,
                  )
                }
              >
                <MessageSquareQuote size={14} strokeWidth={1.9} />
                Use This Page in Chat
              </button>
            </div>
          </>
        ) : (
          <div className="axo-browser-empty">
            <Globe2 size={26} strokeWidth={1.5} />
            <strong>Nothing open yet</strong>
            <p>
              Type an address above and press Enter. Axo renders the page on the
              device, so clicks and typing reach the real page.
            </p>
            <button
              type="button"
              className="axo-btn axo-btn-small"
              disabled={busy}
              onClick={() => void openUrl(address)}
            >
              Open example.com
            </button>
          </div>
        )}
        {error ? <p className="axo-browser-error">{error}</p> : null}
      </div>
    </section>
  );
}
