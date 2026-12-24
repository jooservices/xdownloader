import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { KindIcon } from "./KindIcon.tsx";
import type { Download } from "./types.ts";

const KINDS: Download["kind"][] = ["video", "audio", "image", "document", "program", "archive", "other"];

describe("KindIcon", () => {
  it.each(KINDS)("draws a hidden icon for %s", (kind) => {
    const { container } = render(<KindIcon kind={kind} />);
    const svg = container.querySelector("svg");
    expect(svg).toHaveAttribute("aria-hidden", "true");
    expect(svg).toHaveAttribute("data-kind", kind);
    expect(svg?.querySelector("path")?.getAttribute("d")).toBeTruthy();
  });

  it("gives every kind its own shape", () => {
    const shapes = KINDS.map((kind) => {
      const { container, unmount } = render(<KindIcon kind={kind} />);
      const d = container.querySelector("path")?.getAttribute("d");
      unmount();
      return d;
    });
    expect(new Set(shapes).size).toBe(KINDS.length);
  });
});
