import { ClipboardPaste, Sparkles, X } from "lucide-react";
import { useState } from "react";
import { api } from "../lib/api";

const ACTIONS = [
  { id: "summarise", label: "Summarise" },
  { id: "reply", label: "Draft a reply" },
  { id: "explain", label: "Explain" },
  { id: "save", label: "Remember" },
] as const;

/**
 * The clipboard companion: copy anything, then summarise, reply to, explain, or
 * remember it without leaving the page. Reading the clipboard needs a user
 * gesture, so the paste box is always available as a fallback.
 */
export function ClipboardCompanion({ onClose }: { onClose: () => void }) {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [result, setResult] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const readClipboard = async () => {
    try {
      const value = await navigator.clipboard.readText();
      if (value.trim()) {
        setText(value.trim());
        setError(null);
        return;
      }
      setError("The clipboard is empty. Paste below instead.");
    } catch {
      setError("Clipboard access is blocked here. Paste below instead.");
    }
  };

  const run = async (action: string) => {
    if (!text.trim() || busy) return;
    setBusy(action);
    setError(null);
    setResult(null);
    try {
      const response = await api.quickAction(action, text.trim());
      setResult(response.result);
    } catch (failure) {
      setError((failure as Error).message);
    } finally {
      setBusy(null);
    }
  };

  const useInChat = () => {
    if (!result) return;
    window.dispatchEvent(new CustomEvent("axo-use-in-chat", { detail: { text: result } }));
    onClose();
  };

  return (
    <div className="axo-companion" role="dialog" aria-label="Clipboard companion">
      <header className="axo-companion-head">
        <span className="axo-companion-title">
          <Sparkles size={14} strokeWidth={1.9} />
          Quick actions
        </span>
        <span className="axo-companion-actions">
          <button type="button" className="axo-icon-btn" onClick={() => void readClipboard()} aria-label="Read clipboard">
            <ClipboardPaste size={14} strokeWidth={1.8} />
          </button>
          <button type="button" className="axo-icon-btn" onClick={onClose} aria-label="Close quick actions">
            <X size={15} strokeWidth={1.8} />
          </button>
        </span>
      </header>

      <textarea
        value={text}
        placeholder="Paste a message, a paragraph, or a link"
        onChange={(event) => setText(event.target.value)}
        rows={4}
      />

      <div className="axo-companion-chips">
        {ACTIONS.map((action) => (
          <button
            key={action.id}
            type="button"
            className="axo-companion-chip"
            disabled={!text.trim() || busy !== null}
            onClick={() => void run(action.id)}
          >
            {busy === action.id ? "Working…" : action.label}
          </button>
        ))}
      </div>

      {result ? (
        <div className="axo-companion-result">
          <p>{result}</p>
          <button type="button" className="axo-companion-open" onClick={useInChat}>
            Continue in chat
          </button>
        </div>
      ) : null}
      {error ? <p className="axo-msg-error">{error}</p> : null}
    </div>
  );
}
