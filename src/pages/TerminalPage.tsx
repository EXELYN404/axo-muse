import { useState } from "react";
import { api } from "../lib/api";

export function TerminalPage() {
  const [command, setCommand] = useState("");
  const [cwd, setCwd] = useState("");
  const [output, setOutput] = useState("");
  const [running, setRunning] = useState(false);
  const [history, setHistory] = useState<string[]>([]);

  async function run() {
    const cmd = command.trim();
    if (!cmd) return;
    setRunning(true);
    setOutput("");
    setHistory((prev) => [cmd, ...prev].slice(0, 20));
    try {
      const data = await api.terminalExec(cmd, cwd.trim() || undefined);
      setOutput(
        `${data.stdout ?? ""}${data.stderr ? `\n[stderr]\n${data.stderr}` : ""}\n[exit ${data.exitCode ?? "?"}]`,
      );
    } catch (err) {
      setOutput(`[error] ${(err as Error).message}`);
    } finally {
      setRunning(false);
    }
  }

  return (
    <div className="axo-page axo-terminal-page">
      <header className="axo-page-head">
        <h1>Terminal</h1>
        <p className="axo-muted">Run shell commands on this device.</p>
      </header>
      <div className="axo-terminal-input">
        <input
          className="axo-input"
          placeholder="cwd (optional)"
          value={cwd}
          onChange={(e) => setCwd(e.target.value)}
        />
        <textarea
          className="axo-input axo-terminal-cmd"
          placeholder="command…  (Enter to run, Shift+Enter for newline)"
          value={command}
          onChange={(e) => setCommand(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              void run();
            }
          }}
          rows={3}
        />
        <button
          type="button"
          className="axo-btn axo-btn-primary"
          disabled={running}
          onClick={() => void run()}
        >
          {running ? "Running…" : "Run"}
        </button>
      </div>
      <pre className="axo-terminal-output">{output || "(no output yet)"}</pre>
      {history.length > 0 && (
        <div className="axo-terminal-history">
          <span className="axo-muted">History</span>
          {history.map((h, i) => (
            <button
              key={i}
              type="button"
              className="axo-terminal-hist-item"
              onClick={() => setCommand(h)}
            >
              {h}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

