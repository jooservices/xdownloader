export type GlyphName = "pause" | "play" | "save_here" | "dots" | "check" | "warn" | "clock" | "sparkle" | "plus" | "inbox" | "cloud_off";

const SHAPES: Record<GlyphName, string> = {
  pause: "M7 5v14M16 5v14",
  play: "M7 4l13 8-13 8z",
  save_here: "M4 4h16v11H4zM8 19h8M12 15v4M9 10l3 3 3-3",
  dots: "M4 12a1 1 0 1 0 2 0 1 1 0 1 0-2 0M11 12a1 1 0 1 0 2 0 1 1 0 1 0-2 0M18 12a1 1 0 1 0 2 0 1 1 0 1 0-2 0",
  check: "M5 12l5 5 9-10",
  warn: "M12 4l9 16H3zM12 10v4M12 17v.01",
  clock: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM12 7v5l3 2",
  sparkle: "M12 3l2 6 6 2-6 2-2 6-2-6-6-2 6-2z",
  plus: "M12 5v14M5 12h14",
  inbox: "M4 4h16v16H4zM4 14h4l2 3h4l2-3h4",
  cloud_off: "M3 3l18 18M8 7a5 5 0 0 1 9 2 4 4 0 0 1 3 6M5 19a4 4 0 0 1 0-8",
};

/** A small drawing for the list: it takes the colour of its text and is hidden from a screen reader. */
export function Glyph(p: { name: GlyphName; size?: number }) {
  const size = p.size ?? 22;
  return (
    <svg
      className="glyph"
      data-glyph={p.name}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="var(--glyph, var(--ink-2))"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d={SHAPES[p.name]} />
    </svg>
  );
}
