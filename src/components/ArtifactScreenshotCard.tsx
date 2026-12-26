import { Download, ExternalLink } from "lucide-react";
import type { Artifact } from "../../shared/types";
import { api } from "../lib/api";

export function ArtifactScreenshotCard({ artifact }: { artifact: Artifact }) {
  return (
    <a
      className="axo-artifact"
      href={api.downloadFileUrl(artifact.path)}
      target="_blank"
      rel="noreferrer noopener"
      download
    >
      <div className="axo-artifact-frame">
        {artifact.frame ? (
          <img src={artifact.frame} alt={`Preview of ${artifact.title}`} />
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
          <ExternalLink size={14} strokeWidth={1.8} />
          <Download size={14} strokeWidth={1.8} />
        </span>
      </div>
    </a>
  );
}
