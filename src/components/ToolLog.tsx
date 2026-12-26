import { ThoughtChain, type ThoughtChainItemType } from "@ant-design/x";
import { Check, Loader2, TriangleAlert } from "lucide-react";
import type { ToolEvent } from "../../shared/types";

export function ToolLog({ tools }: { tools: ToolEvent[] }) {
  if (!tools.length) return null;
  const items: ThoughtChainItemType[] = tools.map((tool) => {
    const Icon =
      tool.status === "running" ? Loader2 : tool.status === "failed" ? TriangleAlert : Check;
    return {
      key: tool.id,
      title: tool.name,
      description: tool.ms !== undefined ? `${tool.ms} ms` : undefined,
      status:
        tool.status === "done" ? "success" : tool.status === "failed" ? "error" : "loading",
      icon: (
        <Icon
          size={13}
          strokeWidth={2.2}
          className={tool.status === "running" ? "axo-spin" : undefined}
        />
      ),
      content: tool.detail ? <span className="axo-tool-detail">{tool.detail}</span> : undefined,
      collapsible: Boolean(tool.detail),
    };
  });

  return (
    <div className="axo-tools">
      <ThoughtChain items={items} />
    </div>
  );
}
