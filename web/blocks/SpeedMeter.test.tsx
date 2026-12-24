import { act, render, screen } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import { LanguageProvider } from "@xdownloader/design/i18n";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { SpeedMeter } from "./SpeedMeter.tsx";

type Props = Partial<Parameters<typeof SpeedMeter>[0]>;

function meter(over: Props = {}) {
  const onLimit = vi.fn();
  const props = { speed: 2_500_000, unit: "MB/s" as const, limit: null, presets: [1_000_000, 5_000_000, null], disabled: false, onLimit, ...over };
  const view = render(
    <LanguageProvider language="en">
      <SpeedMeter {...props} />
    </LanguageProvider>,
  );
  const again = (next: Props) =>
    view.rerender(
      <LanguageProvider language="en">
        <SpeedMeter {...props} {...next} />
      </LanguageProvider>,
    );
  return { onLimit, again, ...view };
}

beforeEach(() => void vi.useFakeTimers({ shouldAdvanceTime: true }));
afterEach(() => void vi.useRealTimers());

it("shows the speed in the chosen unit and the other unit beside it", () => {
  meter();
  expect(screen.getByRole("button", { name: /Speed: 2\.5 MB\/s/ })).toBeInTheDocument();
  expect(screen.getByText("20.0 Mbit/s")).toBeInTheDocument();
});

it("shows bits first when the unit is Mbit/s", () => {
  meter({ unit: "Mbit/s" });
  expect(screen.getByText("20.0 Mbit/s", { selector: "strong" })).toBeInTheDocument();
  expect(screen.getByText("2.5 MB/s")).toBeInTheDocument();
});

it("shows the limit instead of the other unit when one is set", () => {
  meter({ limit: 5_000_000 });
  expect(screen.getByText("up to 5.0 MB/s")).toBeInTheDocument();
});

it("opens the limits, marks the current one and reports a choice", async () => {
  const { onLimit } = meter({ limit: 1_000_000 });
  const trigger = screen.getByRole("button", { name: /Speed:/ });
  expect(trigger).toHaveAttribute("aria-expanded", "false");
  await userEvent.click(trigger);
  expect(trigger).toHaveAttribute("aria-expanded", "true");
  expect(screen.getByRole("button", { name: "1.0 MB/s" })).toHaveAttribute("aria-pressed", "true");
  expect(screen.getByRole("button", { name: "No limit" })).toHaveAttribute("aria-pressed", "false");
  await userEvent.click(screen.getByRole("button", { name: "No limit" }));
  expect(onLimit).toHaveBeenCalledWith(null);
  expect(trigger).toHaveAttribute("aria-expanded", "false");
});

it("closes with Escape and gives the focus back", async () => {
  meter();
  const trigger = screen.getByRole("button", { name: /Speed:/ });
  await userEvent.click(trigger);
  await userEvent.keyboard("{Escape}");
  expect(trigger).toHaveAttribute("aria-expanded", "false");
  expect(trigger).toHaveFocus();
});

it("ignores other keys and closes with a click outside", async () => {
  meter();
  const trigger = screen.getByRole("button", { name: /Speed:/ });
  await userEvent.click(trigger);
  await userEvent.keyboard("a");
  expect(trigger).toHaveAttribute("aria-expanded", "true");
  await userEvent.click(document.body);
  expect(trigger).toHaveAttribute("aria-expanded", "false");
});

it("stays shut and cannot open while disabled", async () => {
  meter({ disabled: true });
  const trigger = screen.getByRole("button", { name: /Speed:/ });
  expect(trigger).toBeDisabled();
  await userEvent.click(trigger);
  expect(trigger).toHaveAttribute("aria-expanded", "false");
});

it("closes the open list when it becomes disabled", async () => {
  const { again } = meter();
  const trigger = screen.getByRole("button", { name: /Speed:/ });
  await userEvent.click(trigger);
  again({ disabled: true });
  expect(trigger).toHaveAttribute("aria-expanded", "false");
});

it("draws the last seconds as a line that grows with each second", () => {
  const { container, again } = meter({ speed: 1_000_000 });
  const points = () => container.querySelector("polyline")?.getAttribute("points") ?? "";
  const first = points();
  again({ speed: 4_000_000 });
  act(() => void vi.advanceTimersByTime(3000));
  expect(points()).not.toBe(first);
});

it("stops sampling when it leaves the page", () => {
  const { unmount } = meter();
  unmount();
  expect(vi.getTimerCount()).toBe(0);
});
