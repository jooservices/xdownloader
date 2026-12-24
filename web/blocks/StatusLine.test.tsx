import { render, screen } from "@testing-library/react";
import { LanguageProvider } from "@xdownloader/design/i18n";
import { describe, expect, it } from "vitest";
import { download } from "./fixtures.ts";
import { StatusLine, leftText } from "./StatusLine.tsx";
import type { Download, Progress } from "./types.ts";

function line(item: Download, progress?: Progress) {
  return render(
    <LanguageProvider language="en">
      <StatusLine item={item} {...(progress ? { progress } : {})} />
    </LanguageProvider>,
  );
}

describe("StatusLine", () => {
  it("shows percent, sizes, speed and time left of a running download", () => {
    const { container } = line(download(), {
      id: "d1",
      done: 10_000_000,
      size: 20_000_000,
      bytes_per_sec: 2_000_000,
      left_seconds: 75,
    });
    expect(container).toHaveTextContent("Downloading");
    expect(container).toHaveTextContent("50%");
    expect(container).toHaveTextContent("10.0 MB of 20.0 MB");
    expect(container).toHaveTextContent("2.0 MB/s");
    expect(container).toHaveTextContent("1:15 left");
  });

  it("without progress it uses the data of the download", () => {
    const { container } = line(download({ state: "paused" }));
    expect(container).toHaveTextContent("Paused");
    expect(container).toHaveTextContent("25%");
    expect(container).not.toHaveTextContent("MB/s");
    expect(container).not.toHaveTextContent("left");
  });

  it("AC3: unknown size shows the bytes and no percent sign", () => {
    const { container } = line(download({ size: null, done: 5_000_000 }));
    expect(container).toHaveTextContent("5.0 MB");
    expect(container.textContent).not.toContain("%");
    expect(container.textContent).not.toContain(" of ");
  });

  it("unknown size from the progress too", () => {
    const { container } = line(download(), {
      id: "d1",
      done: 5_000_000,
      size: null,
      bytes_per_sec: 0,
      left_seconds: null,
    });
    expect(container.textContent).not.toContain("%");
  });

  it("a finished download shows 100% and no speed", () => {
    const { container } = line(download({ state: "completed", done: 20_000_000 }), {
      id: "d1",
      done: 99_000_000,
      size: 20_000_000,
      bytes_per_sec: 5,
      left_seconds: 0,
    });
    expect(container).toHaveTextContent("Completed");
    expect(container).toHaveTextContent("100%");
    expect(container).not.toHaveTextContent("MB/s");
  });

  it("size 0 shows no percent", () => {
    const { container } = line(download({ size: 0, done: 0 }));
    expect(container.textContent).not.toContain("%");
  });

  it("has a text for every state", () => {
    const states = ["held", "queued", "running", "paused", "completed", "failed"] as const;
    for (const state of states) {
      const { container, unmount } = line(download({ state }));
      expect(container.textContent?.length).toBeGreaterThan(0);
      unmount();
    }
    expect(screen.queryByText("state.held")).toBeNull();
  });
});

describe("leftText", () => {
  it.each([
    [5, "0:05"],
    [75, "1:15"],
    [3600, "1:00:00"],
    [3725, "1:02:05"],
  ])("%i seconds is %s", (seconds, text) => {
    expect(leftText(seconds)).toBe(text);
  });
});
