export function AxoMark({ size = 18 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 512 512" aria-hidden="true">
      <defs>
        <linearGradient id="axo-mark-grad" x1="0.15" y1="0" x2="0.85" y2="1">
          <stop offset="0" stopColor="#F4F4F5" />
          <stop offset="0.5" stopColor="#7DD3FC" />
          <stop offset="1" stopColor="#38BDF8" />
        </linearGradient>
      </defs>
      <path
        d="M146 374 L230 138 H282 L366 374 H308 L291 324 H221 L204 374 Z"
        fill="url(#axo-mark-grad)"
      />
      <path d="M236 300 L256 242 L276 300 Z" fill="#09090B" fillOpacity="0.62" />
      <path
        d="M150 404 L362 404"
        stroke="#38BDF8"
        strokeOpacity="0.55"
        strokeWidth="14"
        strokeLinecap="round"
      />
    </svg>
  );
}

/**
 * The cream plush mascot. It belongs to the empty Chat screen only, so the
 * greeting stays warm without covering an active conversation.
 */
export function Mascot({ mood = "calm" }: { mood?: "calm" | "thinking" }) {
  return (
    <div className="axo-mascot" data-mood={mood}>
      <svg viewBox="0 0 200 200" role="img" aria-label="Axo mascot">
        <defs>
          <linearGradient id="plush" x1="0.2" y1="0" x2="0.8" y2="1">
            <stop offset="0" stopColor="#FBF3E3" />
            <stop offset="0.55" stopColor="#F1E4CD" />
            <stop offset="1" stopColor="#DCCBB0" />
          </linearGradient>
          <linearGradient id="plush-shade" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0" stopColor="#FFFFFF" stopOpacity="0.55" />
            <stop offset="1" stopColor="#FFFFFF" stopOpacity="0" />
          </linearGradient>
          <radialGradient id="plush-blush" cx="0.5" cy="0.5" r="0.5">
            <stop offset="0" stopColor="#E7B9A4" stopOpacity="0.55" />
            <stop offset="1" stopColor="#E7B9A4" stopOpacity="0" />
          </radialGradient>
        </defs>
        <ellipse cx="100" cy="178" rx="52" ry="7" fill="#000" opacity="0.13" />
        <g className="axo-mascot-body">
          <path
            d="M52 96c0-33 21-54 48-54s48 21 48 54v30c0 30-21 50-48 50s-48-20-48-50Z"
            fill="url(#plush)"
            stroke="#CDBBA0"
            strokeWidth="1.4"
          />
          <path
            d="M60 84c4-24 20-38 40-38s36 14 40 38Z"
            fill="url(#plush-shade)"
          />
          <ellipse cx="52" cy="74" rx="15" ry="16" fill="#EFE1C9" stroke="#CDBBA0" strokeWidth="1.3" />
          <ellipse cx="148" cy="74" rx="15" ry="16" fill="#EFE1C9" stroke="#CDBBA0" strokeWidth="1.3" />
          <ellipse cx="52" cy="74" rx="7" ry="8" fill="#E0CFB4" />
          <ellipse cx="148" cy="74" rx="7" ry="8" fill="#E0CFB4" />
          <ellipse cx="76" cy="110" rx="12" ry="10" fill="url(#plush-blush)" />
          <ellipse cx="124" cy="110" rx="12" ry="10" fill="url(#plush-blush)" />
          <g className="axo-mascot-eyes" fill="#3F4A3B">
            <ellipse cx="80" cy="96" rx="6.2" ry="7.4" />
            <ellipse cx="120" cy="96" rx="6.2" ry="7.4" />
          </g>
          <circle cx="82" cy="93" r="1.9" fill="#FDFBF6" opacity="0.9" />
          <circle cx="122" cy="93" r="1.9" fill="#FDFBF6" opacity="0.9" />
          <path
            d="M93 116c2.6 3.4 11.4 3.4 14 0"
            stroke="#8A7B62"
            strokeWidth="2.4"
            strokeLinecap="round"
            fill="none"
          />
          <path
            d="M66 140c8 10 20 15 34 15s26-5 34-15"
            stroke="#E4D3B8"
            strokeWidth="1.6"
            fill="none"
            opacity="0.9"
          />
        </g>
      </svg>
    </div>
  );
}

export function MascotHome({ greeting }: { greeting: string }) {
  return (
    <div className="axo-home">
      <Mascot />
      <span className="axo-mascot-badge">Axo</span>
      <h1 className="axo-home-title">{greeting}</h1>
      <p className="axo-home-sub">What should we get done today?</p>
    </div>
  );
}
