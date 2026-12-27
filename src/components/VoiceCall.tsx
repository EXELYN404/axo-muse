import { AxoCallingMascot, type CallingState } from "./mascot/AxoCallingMascot";

function formatDuration(seconds: number) {
  const m = Math.floor(seconds / 60);
  const s = seconds % 60;
  return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
}

export function IncomingCallScreen({
  reason,
  title,
  onAccept,
  onReject,
  onSnooze,
}: {
  reason: string;
  title: string;
  onAccept: () => void;
  onReject: () => void;
  onSnooze: () => void;
}) {
  return (
    <div className="voice-incoming" role="dialog" aria-label="Incoming call">
      <div className="voice-incoming-card">
        <p className="voice-incoming-label">AXO PERSONAL ASSISTANT • INCOMING CALL</p>
        <AxoCallingMascot state="ringing" />
        <h2 className="voice-incoming-name">Axo</h2>
        <p className="voice-incoming-reason">{reason}</p>
        {title ? <p className="voice-incoming-title">{title}</p> : null}
        <div className="voice-incoming-actions">
          <button type="button" className="voice-btn voice-btn-reject" onClick={onReject} aria-label="Tolak">
            <svg width="28" height="28" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
              <path d="M18 6L6 18M6 6l12 12" />
            </svg>
          </button>
          <button type="button" className="voice-btn voice-btn-snooze" onClick={onSnooze} aria-label="Ingatkan 5 menit lagi">
            5m
          </button>
          <button type="button" className="voice-btn voice-btn-accept" onClick={onAccept} aria-label="Angkat">
            <svg width="28" height="28" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
              <path d="M22 16.92v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.5 19.5 0 0 1-6-6 19.79 19.79 0 0 1-3.07-8.67A2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72c.127.96.361 1.903.7 2.81a2 2 0 0 1-.45 2.11L8.09 9.91a16 16 0 0 0 6 6l1.27-1.27a2 2 0 0 1 2.11-.45c.907.339 1.85.573 2.81.7A2 2 0 0 1 22 16.92z" />
            </svg>
          </button>
        </div>
      </div>
    </div>
  );
}

export function ActiveCallScreen({
  state,
  duration,
  subtitle,
  muted,
  speaker,
  subtitlesEnabled,
  onMute,
  onSpeaker,
  onSubtitle,
  onHangup,
  onMinimize,
}: {
  state: CallingState;
  duration: number;
  subtitle: string;
  muted: boolean;
  speaker: boolean;
  subtitlesEnabled: boolean;
  onMute: () => void;
  onSpeaker: () => void;
  onSubtitle: () => void;
  onHangup: () => void;
  onMinimize: () => void;
}) {
  return (
    <div className="voice-active" role="dialog" aria-label="Active call">
      <div className="voice-active-card">
        <button type="button" className="voice-minimize" onClick={onMinimize} aria-label="Minimize">
          —
        </button>
        <p className="voice-active-status">Connected • {formatDuration(duration)}</p>
        <AxoCallingMascot state={state} />
        <h2 className="voice-active-name">Axo</h2>
        <div className="voice-visualizer" aria-hidden="true">
          <span />
          <span />
          <span />
          <span />
        </div>
        {subtitlesEnabled && subtitle ? (
          <p className="voice-subtitle">{subtitle}</p>
        ) : null}
        <div className="voice-active-controls">
          <button type="button" className={`voice-ctrl${muted ? " on" : ""}`} onClick={onMute}>
            Mute
          </button>
          <button type="button" className={`voice-ctrl${speaker ? " on" : ""}`} onClick={onSpeaker}>
            Speaker
          </button>
          <button type="button" className={`voice-ctrl${subtitlesEnabled ? " on" : ""}`} onClick={onSubtitle}>
            Subtitle
          </button>
          <button type="button" className="voice-ctrl voice-ctrl-hangup" onClick={onHangup}>
            End
          </button>
        </div>
      </div>
    </div>
  );
}

export function FloatingCallPill({ duration, onClick }: { duration: number; onClick: () => void }) {
  return (
    <button type="button" className="voice-pill" onClick={onClick} aria-label="Return to call">
      <span className="voice-pill-dot" />
      Axo • {formatDuration(duration)}
    </button>
  );
}
