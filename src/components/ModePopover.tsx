import {
  Code2,
  FileText,
  MessageCircle,
  Presentation,
  Table2,
  Telescope,
  ChevronUp,
} from "lucide-react";
import { useEffect, useRef } from "react";
import type { ModeId } from "../../shared/types";
import { MODES, modeById } from "../lib/modes";

const ICONS = {
  chat: MessageCircle,
  document: FileText,
  research: Telescope,
  coding: Code2,
  slides: Presentation,
  spreadsheet: Table2,
} as const;

export function ModePopover({
  mode,
  open,
  onChange,
  onOpenChange,
}: {
  mode: ModeId;
  open: boolean;
  onChange: (mode: ModeId) => void;
  onOpenChange: (open: boolean) => void;
}) {
  const anchor = useRef<HTMLDivElement>(null);
  const active = modeById(mode);
  const ActiveIcon = ICONS[mode];

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      if (!anchor.current?.contains(event.target as Node)) onOpenChange(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") onOpenChange(false);
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [open, onOpenChange]);

  return (
    <div className="axo-mode-anchor" ref={anchor}>
      <button
        type="button"
        className="axo-mode-toggle"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={`Mode: ${active.label}`}
        onClick={() => onOpenChange(!open)}
      >
        <ActiveIcon size={15} strokeWidth={1.9} />
        <span>{active.label}</span>
        <ChevronUp
          size={13}
          strokeWidth={2}
          className="axo-mode-chevron"
          data-open={open}
        />
      </button>
      {open ? (
        <div className="axo-mode-popover" role="menu" aria-label="Choose a mode">
          <p className="axo-mode-title">Mode</p>
          {MODES.map((item) => {
            const Icon = ICONS[item.id];
            return (
              <button
                key={item.id}
                type="button"
                role="menuitemradio"
                aria-checked={item.id === mode}
                className="axo-mode-item"
                onClick={() => {
                  onChange(item.id);
                  onOpenChange(false);
                }}
              >
                <span className="axo-mode-icon">
                  <Icon size={16} strokeWidth={1.8} />
                </span>
                <span className="axo-mode-copy">
                  <strong>{item.label}</strong>
                  <small>{item.hint}</small>
                </span>
              </button>
            );
          })}
        </div>
      ) : null}
    </div>
  );
}
