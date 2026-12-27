import { useEffect, useState } from "react";

export type CallingState = "ringing" | "listening" | "thinking" | "speaking";

export function AxoCallingMascot({ state = "ringing" }: { state?: CallingState }) {
  const [level, setLevel] = useState(0);

  useEffect(() => {
    if (state !== "listening") {
      setLevel(0);
      return;
    }
    let raf = 0;
    const tick = () => {
      setLevel(0.3 + Math.random() * 0.7);
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, [state]);

  return (
    <div className={`axo-calling-mascot state-${state}`} aria-hidden="true">
      <span className="axo-calling-body" />
      <span className="axo-calling-face">
        <i />
        <i />
        <b />
      </span>
      <span className="axo-calling-phone" />
      {state === "ringing" ? <span className="axo-calling-waves" /> : null}
      {state === "listening" ? (
        <span
          className="axo-calling-mic-wave"
          style={{ transform: `scaleY(${level})` }}
        />
      ) : null}
      {state === "speaking" ? <span className="axo-calling-aura" /> : null}
    </div>
  );
}
