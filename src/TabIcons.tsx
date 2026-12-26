import type { ReactNode, SVGProps } from "react";

// Tab bar glyphs drawn on a 24pt grid with rounded 2pt strokes, matching the
// weight of the system tab bar symbols used by the original open-muse app.
type IconProps = { size?: number; strokeWidth?: number } & Omit<
  SVGProps<SVGSVGElement>,
  "children"
>;

function Glyph({
  size = 24,
  strokeWidth = 2,
  children,
  ...rest
}: IconProps & { children: ReactNode }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={strokeWidth}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      {...rest}
    >
      {children}
    </svg>
  );
}

export function ChatGlyph(props: IconProps) {
  return (
    <Glyph {...props}>
      <path d="M12.4 3.4c-5.2 0-9.4 3.4-9.4 7.7 0 2.1 1 4 2.7 5.4.2 1.4-.3 2.8-1.4 3.9 1.9.2 3.8-.4 5-1.5.9.2 2 .4 3.1.4 5.2 0 9.4-3.5 9.4-7.9S17.6 3.4 12.4 3.4Z" />
    </Glyph>
  );
}

export function ProjectsGlyph(props: IconProps) {
  return (
    <Glyph {...props}>
      <path d="M3.2 7.4A2.4 2.4 0 0 1 5.6 5h3.6l2 2.2h7.2a2.4 2.4 0 0 1 2.4 2.4v7.2a2.4 2.4 0 0 1-2.4 2.4H5.6a2.4 2.4 0 0 1-2.4-2.4Z" />
      <path d="M3.4 10.2h17.2" />
    </Glyph>
  );
}

export function BrowserGlyph(props: IconProps) {
  return (
    <Glyph {...props}>
      <circle cx="12" cy="12" r="8.8" />
      <path d="M3.4 12h17.2" />
      <path d="M12 3.2c2.4 2.4 3.6 5.4 3.6 8.8s-1.2 6.4-3.6 8.8c-2.4-2.4-3.6-5.4-3.6-8.8S9.6 5.6 12 3.2Z" />
    </Glyph>
  );
}

export function GoalsGlyph(props: IconProps) {
  return (
    <Glyph {...props}>
      <rect x="3.2" y="3.2" width="17.6" height="17.6" rx="4.4" />
      <path d="m8.2 12.4 2.7 3.1 5-6.6" />
    </Glyph>
  );
}

export function SettingsGlyph(props: IconProps) {
  return (
    <Glyph {...props}>
      <circle cx="12" cy="12" r="3.1" />
      <path d="M12 2.9v2.2M12 18.9v2.2M4.6 6.9l1.9 1.1M17.5 16l1.9 1.1M2.9 12h2.2M18.9 12h2.2M4.6 17.1l1.9-1.1M17.5 8l1.9-1.1" />
    </Glyph>
  );
}
