/**
 * The original open-muse companion: the cream plush body (plush.png) with a
 * CSS face that idles, looks around and blinks, and puts on headphones with
 * a laptop while it works. It appears large on the empty Chat screen and in
 * the header status pill.
 */
export function CompanionAvatar({
  working = false,
  alive = false,
}: {
  working?: boolean;
  alive?: boolean;
}) {
  return (
    <span
      className={`companion-avatar${working ? " working" : ""}${alive ? " alive" : ""}`}
      aria-hidden="true"
    >
      <span className="companion-body" />
      <span className="companion-face">
        <i />
        <i />
        <b />
      </span>
      <span className="companion-headphones" />
      <span className="companion-laptop" />
    </span>
  );
}

/** The plush mascot, shown larger on the empty Chat screen. */
export function Mascot({ working = false }: { working?: boolean }) {
  return (
    <div className="axo-mascot" data-mood={working ? "thinking" : "calm"}>
      <CompanionAvatar alive working={working} />
    </div>
  );
}

export function MascotHome({ greeting }: { greeting: string }) {
  return (
    <div className="axo-home">
      <Mascot />
      <span className="axo-mascot-badge">Axo</span>
      <h1 className="axo-home-title">{greeting}</h1>
      <p className="axo-home-sub">What's on your mind?</p>
    </div>
  );
}
