import { TriangleAlert } from "lucide-react";
import type { ChatMessage } from "../../shared/types";
import { ApprovalCard } from "./ApprovalCard";
import { ArtifactScreenshotCard } from "./ArtifactScreenshotCard";
import { Markdown } from "./Markdown";
import { AxoMark } from "./Mascot";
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
            <div className="axo-bubble">{message.content}</div>
          </div>
        ) : (
          <article key={message.id} className="axo-msg axo-msg-assistant">
            <header className="axo-msg-head">
              <span className="axo-avatar">
                <AxoMark size={14} />
              </span>
              <strong>Axo</strong>
              {message.model ? (
                <span className="axo-msg-model" title={message.provider}>
                  {message.model}
                </span>
              ) : null}
            </header>
            {message.tools?.length ? <ToolLog tools={message.tools} /> : null}
            {message.content ? <Markdown>{message.content}</Markdown> : null}
            {message.streaming && !message.content ? (
              <div className="axo-typing" aria-label="Axo is thinking">
                <span />
                <span />
                <span />
              </div>
            ) : null}
            {message.streaming && message.content ? (
              <span className="axo-caret" aria-hidden="true" />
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
