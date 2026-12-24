import { render } from "@testing-library/react";
import { expect, it } from "vitest";
import { Glyph, type GlyphName } from "./Glyph.tsx";

const NAMES: GlyphName[] = ["pause", "play", "save_here", "dots", "check", "warn", "clock", "sparkle", "plus", "inbox", "cloud_off"];

it.each(NAMES)("%s is a hidden drawing with a path", (name) => {
  const { container } = render(<Glyph name={name} />);
  const svg = container.querySelector("svg");
  expect(svg).toHaveAttribute("aria-hidden", "true");
  expect(svg).toHaveAttribute("data-glyph", name);
  expect(svg?.querySelector("path")?.getAttribute("d")?.length).toBeGreaterThan(5);
});

it("is 20 wide unless told, and takes the size it is given", () => {
  expect(render(<Glyph name="play" />).container.querySelector("svg")).toHaveAttribute("width", "20");
  expect(render(<Glyph name="play" size={44} />).container.querySelector("svg")).toHaveAttribute("height", "44");
});
