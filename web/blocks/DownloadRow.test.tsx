import { fireEvent, render, screen } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import { LanguageProvider } from "@xdownloader/design/i18n";
import { describe, expect, it, vi } from "vitest";

const drawn = vi.hoisted(() => ({ count: 0 }));
vi.mock("./KindIcon.tsx", async (original) => {
  const real = await original<typeof import("./KindIcon.tsx")>();
  return {
    KindIcon: (props: Parameters<typeof real.KindIcon>[0]) => {
      drawn.count += 1;
      return real.KindIcon(props);
    },
  };
});
import { DownloadRow } from "./DownloadRow.tsx";
import { download } from "./fixtures.ts";
import type { RowActions } from "./types.ts";

function actions(): RowActions {
  return { toggle: vi.fn(), select: vi.fn(), menu: vi.fn(), act: vi.fn() };
}

function row(over: Parameters<typeof download>[0], selected = false, act = actions()) {
  const tree = (item = download(over)) => (
    <LanguageProvider language="en">
      <DownloadRow item={item} selected={selected} act={act} />
    </LanguageProvider>
  );
  return { act, tree, ...render(tree()) };
}

describe("DownloadRow", () => {
  it("shows name, site and the status line", () => {
    const { container } = row({});
    expect(screen.getByText("movie.mkv")).toBeInTheDocument();
    expect(container).toHaveTextContent("example.com");
    expect(container).toHaveTextContent("25%");
  });

  it("AC3: size null, done 5 MB shows the bytes and no percent sign", () => {
    const { container } = row({ size: null, done: 5_000_000 });
    expect(container).toHaveTextContent("5.0 MB");
    expect(container.textContent).not.toContain("%");
    expect(container.querySelector(".strip-moving")).not.toBeNull();
  });

  it("live progress wins over the stored data", () => {
    const item = download();
    render(
      <LanguageProvider language="en">
        <DownloadRow
          item={item}
          progress={{ id: "d1", done: 10_000_000, size: 20_000_000, bytes_per_sec: 1_000_000, left_seconds: 10 }}
          selected={false}
          act={actions()}
        />
      </LanguageProvider>,
    );
    expect(screen.getByText("50%")).toBeInTheDocument();
    expect(screen.getByText("1.0 MB/s")).toBeInTheDocument();
  });

  it("the checkbox toggles, a click selects, shift-click selects a range", async () => {
    const { act } = row({});
    await userEvent.click(screen.getByRole("checkbox"));
    expect(act.toggle).toHaveBeenCalledWith("d1");
    fireEvent.click(screen.getByText("movie.mkv"));
    expect(act.select).toHaveBeenLastCalledWith("d1", false);
    fireEvent.click(screen.getByText("movie.mkv"), { shiftKey: true });
    expect(act.select).toHaveBeenLastCalledWith("d1", true);
  });

  it("the menu button asks for the menu of this download", async () => {
    const { act } = row({});
    await userEvent.click(screen.getByRole("button", { name: "Actions" }));
    expect(act.menu).toHaveBeenCalledWith("d1");
  });

  it("the selected row is marked", () => {
    row({}, true);
    expect(screen.getByRole("checkbox")).toBeChecked();
    expect(screen.getByRole("row")).toHaveAttribute("aria-selected", "true");
  });

  it("draws itself again only when its data changes", () => {
    const item = download();
    const act = actions();
    const tree = (i = item) => (
      <LanguageProvider language="en">
        <DownloadRow item={i} selected={false} act={act} />
      </LanguageProvider>
    );
    drawn.count = 0;
    const { rerender } = render(tree());
    expect(drawn.count).toBe(1);
    rerender(tree());
    expect(drawn.count).toBe(1);
    rerender(tree({ ...item, done: 6_000_000 }));
    expect(drawn.count).toBe(2);
  });
});
