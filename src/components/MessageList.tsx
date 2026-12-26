import { Bubble } from "@ant-design/x";
import { TriangleAlert } from "lucide-react";
import type { ChatMessage } from "../../shared/types";
import { ApprovalCard } from "./ApprovalCard";
import { ArtifactScreenshotCard } from "./ArtifactScreenshotCard";
import { Markdown } from "./Markdown";
import { ToolLog } from "./ToolLog";

export function MessageList({
  messages,
  onDecide,
}: {
  messages: ChatMessage[];
  onDecide: (id: string, approve: boolean) => void;
}) {
  return (
    <div className="axo-thread">
      {messages.map((message) =>
        message.role === "user" ? (
          <div key={message.id} className="axo-msg axo-msg-user">
            <Bubble
              placement="end"
              variant="borderless"
              rootClassName="axo-bubble-row"
              content={message.content}
              contentRender={(content) => (
                <span className="axo-user-text">{String(content)}</span>
              )}
              styles={{
                content: {
                  background: "var(--user-bubble)",
                  color: "#FFFFFF",
                  borderRadius: "22px",
                  padding: "11px 16px",
                  maxWidth: "87%",
                  fontSize: "16px",
                  lineHeight: "1.45",
                  boxShadow: "none",
                },
              }}
            />
          </div>
        ) : (
          <article key={message.id} className="axo-msg axo-msg-assistant">
            {message.tools?.length ? <ToolLog tools={message.tools} /> : null}
            {message.content ? (
              <Bubble
                placement="start"
                variant="borderless"
                rootClassName="axo-bubble-row"
                streaming={Boolean(message.streaming)}
                content={message.content}
                contentRender={(content) => (
                  <Markdown streaming={Boolean(message.streaming)}>
                    {String(content)}
                  </Markdown>
                )}
                styles={{
                  content: {
                    background: "var(--chat-gray)",
                    color: "var(--ink)",
                    borderRadius: "22px",
                    padding: "11px 16px",
                    maxWidth: "94%",
                    fontSize: "16px",
                    lineHeight: "1.5",
                    boxShadow: "none",
                  },
                }}
              />
            ) : null}
            {message.streaming && !message.content ? (
              <div className="chat-typing" role="status" aria-label="Axo is thinking">
                <i />
                <i />
                <i />
              </div>
            ) : null}
            {message.approval ? (
              <ApprovalCard approval={message.approval} onDecide={onDecide} />
            ) : null}
            {message.artifacts?.length
              ? message.artifacts.map((artifact) => (
                  <ArtifactScreenshotCard key={artifact.path} artifact={artifact} />
                ))
              : null}
            {message.error ? (
              <p className="axo-msg-error">
                <TriangleAlert size={14} strokeWidth={1.9} />
                {message.error}
              </p>
            ) : null}
          </article>
        ),
      )}
    </div>
  );
}
