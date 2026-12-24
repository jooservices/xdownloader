import type { Kind } from "./types.ts";

const SHAPES: Record<Kind, string> = {
  video: "M4 5h12v14H4zM16 10l5-3v10l-5-3z",
  audio: "M9 18V6l10-2v12M9 18a3 3 0 1 1-3-3M19 16a3 3 0 1 1-3-3",
  image: "M3 5h18v14H3zM7 15l4-5 3 4 2-2 3 3",
  document: "M6 3h9l4 4v14H6zM9 12h7M9 16h7",
  program: "M4 5h16v14H4zM8 10l3 2-3 2M13 14h3",
  archive: "M5 4h14v4H5zM6 8v12h12V8M10 12h4",
  other: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM12 8v5M12 16v1",
};

/** A small picture of the kind of file; the name of the kind is never needed to read the row. */
export function KindIcon(p: { kind: Kind }) {
  return (
    <svg
      className="kind-icon"
      data-kind={p.kind}
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="var(--ink-2)"
      strokeWidth="1.6"
      aria-hidden="true"
    >
      <path d={SHAPES[p.kind]} />
    </svg>
  );
}
