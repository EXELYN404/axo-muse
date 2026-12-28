import { Download, ExternalLink, LayoutTemplate } from "lucide-react";
import { useState } from "react";
import type { Artifact } from "../../shared/types";
import { api } from "../lib/api";
import { BinaryPreview } from "./BinaryPreview";
import { CanvasPanel } from "./CanvasPanel";

const BINARY_EXTENSIONS = new Set(["docx", "xlsx", "pptx", "pdf", "csv"]);

export function ArtifactScreenshotCard({ artifact }: { artifact: Artifact }) {
  const ext = artifact.path.split(".").pop()?.toLowerCase() ?? "";
  const isBinary = BINARY_EXTENSIONS.has(ext);
  const isPage = ext === "html" || ext === "htm";
  const showClientPreview = Boolean(artifact.clientRender) || (isBinary && !artifact.frame);
  const [canvasOpen, setCanvasOpen] = useState(false);

  return (
    <div className="axo-artifact">
      <div className="axo-artifact-frame">
        {artifact.frame ? (
          <img src={artifact.frame} alt={`Preview of ${artifact.title}`} />
        ) : showClientPreview ? (
          <BinaryPreview path={artifact.path} url={artifact.url} />
        ) : (
          <span className="axo-artifact-pending">Preview queued</span>
        )}
      </div>
      <div className="axo-artifact-meta">
        <div>
          <strong>{artifact.title}</strong>
          {artifact.path && artifact.path !== artifact.title ? <small>{artifact.path}</small> : null}
        </div>
        <span className="axo-artifact-actions">
          {isPage ? (
            <button
              type="button"
              className="axo-icon-btn"
              onClick={() => setCanvasOpen(true)}
              aria-label={`Open ${artifact.title} in Canvas`}
            >
              <LayoutTemplate size={14} strokeWidth={1.8} />
            </button>
          ) : null}
          <a
            className="axo-icon-btn"
            href={api.fileUrl(artifact.path)}
            target="_blank"
            rel="noreferrer noopener"
            aria-label={`Open ${artifact.title}`}
          >
            <ExternalLink size={14} strokeWidth={1.8} />
          </a>
          <a
            className="axo-icon-btn"
            href={api.downloadFileUrl(artifact.path)}
            download
            aria-label={`Download ${artifact.title}`}
          >
            <Download size={14} strokeWidth={1.8} />
          </a>
        </span>
      </div>
      {canvasOpen && isPage ? (
        <CanvasPanel
          path={artifact.path}
          title={artifact.title}
          onClose={() => setCanvasOpen(false)}
        />
      ) : null}
    </div>
  );
}
