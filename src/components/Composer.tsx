import { ArrowUp, Square } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { ModeId } from "../../shared/types";
import { modeById } from "../lib/modes";
import { ModePopover } from "./ModePopover";

export function Composer({
  mode,
  onModeChange,
  value,
  onValueChange,
  onSend,
  onStop,
  streaming,
  prefillKey,
}: {
  mode: ModeId;
  onModeChange: (mode: ModeId) => void;
  value: string;
  onValueChange: (value: string) => void;
  onSend: () => void;
  onStop: () => void;
  streaming: boolean;
  prefillKey?: number;
}) {
  const [modeOpen, setModeOpen] = useState(false);
  const field = useRef<HTMLTextAreaElement>(null);
  const definition = modeById(mode);

  useEffect(() => {
    const node = field.current;
    if (!node) return;
    node.style.height = "auto";
    node.style.height = `${Math.min(node.scrollHeight, 132)}px`;
  }, [value]);

  useEffect(() => {
    if (prefillKey !== undefined) field.current?.focus();
  }, [prefillKey]);

  return (
    <div className="axo-composer-wrap">
      <div className="axo-composer" data-streaming={streaming}>
        <textarea
          ref={field}
          className="axo-composer-input"
          rows={1}
          value={value}
          placeholder={`Message Axo · ${definition.label}`}
          aria-label="Message Axo"
          onChange={(event) => onValueChange(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.shiftKey) {
              event.preventDefault();
              if (!streaming) onSend();
            }
          }}
        />
        <div className="axo-composer-bar">
          <ModePopover
            mode={mode}
            open={modeOpen}
            onChange={onModeChange}
            onOpenChange={setModeOpen}
          />
          <span className="axo-composer-spacer" />
          {streaming ? (
            <button
              type="button"
              className="axo-send axo-send-stop"
              aria-label="Stop generating"
              onClick={onStop}
            >
              <Square size={14} fill="currentColor" strokeWidth={0} />
            </button>
          ) : (
            <button
              type="button"
              className="axo-send"
              aria-label="Send message"
              disabled={!value.trim()}
              onClick={onSend}
            >
              <ArrowUp size={18} strokeWidth={2.4} />
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
