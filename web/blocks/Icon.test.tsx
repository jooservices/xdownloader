import { render } from "@testing-library/react";
import { expect, it } from "vitest";
import { Icon, ICON_NAMES } from "./Icon.tsx";

it("draws every named icon as a hidden svg of the asked size", () => {
  for (const name of ICON_NAMES) {
    const { container, unmount } = render(<Icon name={name} size={20} />);
    const svg = container.querySelector("svg");
    expect(svg).toHaveAttribute("aria-hidden", "true");
    expect(svg).toHaveAttribute("width", "20");
    expect(svg?.children.length).toBeGreaterThan(0);
    unmount();
  }
});

it("uses 18 px when no size is given", () => {
  const { container } = render(<Icon name="plus" />);
  expect(container.querySelector("svg")).toHaveAttribute("width", "18");
});
