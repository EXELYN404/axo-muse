import { Download, ExternalLink } from "lucide-react";
import type { Artifact } from "../../shared/types";
import { api } from "../lib/api";
import { BinaryPreview } from "./BinaryPreview";

const BINARY_EXTENSIONS = new Set(["docx", "xlsx", "pptx", "pdf", "csv"]);

export function ArtifactScreenshotCard({ artifact }: { artifact: Artifact }) {
  const ext = artifact.path.split(".").pop()?.toLowerCase() ?? "";
  const isBinary = BINARY_EXTENSIONS.has(ext);
  const showClientPreview = Boolean(artifact.clientRender) || (isBinary && !artifact.frame);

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
          <small>{artifact.path}</small>
        </div>
        <span className="axo-artifact-actions">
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
    </div>
  );
}
