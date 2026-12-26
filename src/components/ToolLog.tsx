import { Check, ChevronDown, Loader2, TriangleAlert } from "lucide-react";
import { useState } from "react";
import type { ToolEvent } from "../../shared/types";

export function ToolLog({ tools }: { tools: ToolEvent[] }) {
  const [expanded, setExpanded] = useState<string | null>(null);
  if (!tools.length) return null;
  return (
    <div className="axo-tools">
      {tools.map((tool) => {
        const open = expanded === tool.id;
        const Icon =
          tool.status === "running"
            ? Loader2
            : tool.status === "failed"
              ? TriangleAlert
              : Check;
        return (
          <button
            key={tool.id}
            type="button"
            className="axo-tool"
            data-status={tool.status}
            data-open={open}
            onClick={() => setExpanded(open ? null : tool.id)}
            aria-expanded={open}
          >
            <span className="axo-tool-icon">
              <Icon
                size={12}
                strokeWidth={2.2}
                className={tool.status === "running" ? "axo-spin" : undefined}
              />
            </span>
            <span className="axo-tool-name">{tool.name}</span>
            {tool.ms !== undefined ? (
              <span className="axo-tool-ms">{tool.ms} ms</span>
            ) : null}
            {tool.detail ? (
              <ChevronDown size={12} className="axo-tool-chevron" />
            ) : null}
            {open && tool.detail ? (
              <span className="axo-tool-detail">{tool.detail}</span>
            ) : null}
          </button>
        );
      })}
    </div>
  );
}
