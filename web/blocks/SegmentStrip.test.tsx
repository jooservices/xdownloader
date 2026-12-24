import { render, screen } from "@testing-library/react";
import { LanguageProvider } from "@xdownloader/design/i18n";
import { describe, expect, it } from "vitest";
import { SegmentStrip } from "./SegmentStrip.tsx";

function strip(p: Parameters<typeof SegmentStrip>[0]) {
  return render(
    <LanguageProvider language="en">
      <SegmentStrip {...p} />
    </LanguageProvider>,
  );
}

const colours = (c: HTMLElement) =>
  [...c.querySelectorAll<HTMLElement>("[data-lane]")].map((e) => e.style.background);

describe("SegmentStrip", () => {
  it("AC1: two lanes show two colours and a text says how much each loaded", () => {
    const { container } = strip({
      size: 100_000_000,
      lanes: ["a", "b"],
      segments: [
        { start: 0, end: 50_000_000, done: 50_000_000, lane: "a" },
        { start: 50_000_000, end: 100_000_000, done: 10_000_000, lane: "b" },
      ],
    });
    expect(colours(container)).toEqual(["var(--route-1)", "var(--route-2)"]);
    const label = screen.getByRole("img").getAttribute("aria-label");
    expect(label).toBe("a: 50.0 MB, b: 10.0 MB");
    expect(screen.getByRole("list")).toBeInTheDocument();
    expect(screen.getAllByRole("listitem")).toHaveLength(2);
  });

  it("one lane has no legend", () => {
    strip({ size: 10, lanes: ["a"], segments: [{ start: 0, end: 10, done: 5, lane: "a" }] });
    expect(screen.queryByRole("list")).toBeNull();
  });

  it("third lane uses route-3 and a fourth one adds a pattern", () => {
    const seg = (lane: string, start: number) => ({ start, end: start + 10, done: 10, lane });
    const { container } = strip({
      size: 40,
      lanes: ["a", "b", "c", "d"],
      segments: [seg("a", 0), seg("b", 10), seg("c", 20), seg("d", 30)],
    });
    expect(colours(container)).toEqual(["var(--route-1)", "var(--route-2)", "var(--route-3)", "var(--route-3)"]);
    const patterned = [...container.querySelectorAll("[data-lane]")].map((e) => e.classList.contains("strip-pattern"));
    expect(patterned).toEqual([false, false, false, true]);
  });

  it("places a segment by its start and the loaded part by done", () => {
    const { container } = strip({
      size: 200,
      lanes: ["a"],
      segments: [{ start: 100, end: 200, done: 50, lane: "a" }],
    });
    const el = container.querySelector<HTMLElement>("[data-lane]");
    expect(el?.style.left).toBe("50%");
    expect(el?.style.width).toBe("25%");
  });

  it("clamps a segment that goes over the size", () => {
    const { container } = strip({
      size: 100,
      lanes: ["a"],
      segments: [{ start: 90, end: 200, done: 90, lane: "a" }],
    });
    expect(container.querySelector<HTMLElement>("[data-lane]")?.style.width).toBe("10%");
  });

  it("a lane that is not in the list is drawn as route-3 with a pattern", () => {
    const { container } = strip({
      size: 10,
      lanes: ["a"],
      segments: [{ start: 0, end: 10, done: 10, lane: "zzz" }],
    });
    expect(colours(container)).toEqual(["var(--route-3)"]);
    expect(container.querySelector("[data-lane]")).toHaveClass("strip-pattern");
  });

  it("a lane with nothing loaded still gets a line in the text", () => {
    strip({ size: 10, lanes: ["a", "b"], segments: [{ start: 0, end: 10, done: 3, lane: "a" }] });
    expect(screen.getByRole("img").getAttribute("aria-label")).toBe("a: 0.0 MB, b: 0.0 MB");
  });

  it("unknown size: a moving strip without value", () => {
    const { container } = strip({ size: null, lanes: ["a"], segments: [] });
    const bar = screen.getByRole("progressbar");
    expect(bar).not.toHaveAttribute("aria-valuenow");
    expect(container.querySelector(".strip-moving")).not.toBeNull();
  });

  it("size 0 is also drawn as a moving strip", () => {
    const { container } = strip({ size: 0, lanes: [], segments: [] });
    expect(container.querySelector(".strip-moving")).not.toBeNull();
  });
});
