import { fireEvent, render, screen } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import { LanguageProvider } from "@xdownloader/design/i18n";
import { expect, it, vi } from "vitest";
import { download } from "./fixtures.ts";
import { ListRow } from "./ListRow.tsx";
import type { Download, ListActions, Progress } from "./types.ts";

const LIVE: Progress = { id: "d1", done: 10_000_000, size: 20_000_000, bytes_per_sec: 42_500_000, left_seconds: 56 };

function actions(): ListActions {
  return { toggle: vi.fn(), pause: vi.fn(), resume: vi.fn(), fix: vi.fn(), saveHere: vi.fn(), menu: vi.fn() };
}

function tree(item: Download, o: { progress?: Progress; selected?: boolean; current?: boolean; act?: ListActions } = {}) {
  return (
    <LanguageProvider language="vi">
      <ListRow item={item} {...(o.progress ? { progress: o.progress } : {})} index={3} selected={o.selected ?? false} {...(o.current ? { current: true } : {})} top={216} height={72} act={o.act ?? actions()} />
    </LanguageProvider>
  );
}

function row(item: Download, o: { progress?: Progress; selected?: boolean; current?: boolean } = {}) {
  const act = actions();
  return { act, ...render(tree(item, { ...o, act })) };
}

it("is a row of the grid at its place, with name, site and the cells of a running download", () => {
  const { container } = row(download({ name: "ubuntu.iso", site: "releases.ubuntu.com", size: 20_000_000 }), { progress: LIVE });
  const line = screen.getByRole("row");
  expect(line).toHaveAttribute("aria-rowindex", "5");
  expect(line).toHaveAttribute("data-state", "running");
  expect(line).toHaveStyle({ height: "72px", transform: "translateY(216px)" });
  expect(screen.getByTitle("ubuntu.iso")).toHaveTextContent("ubuntu.iso");
  expect(container).toHaveTextContent("releases.ubuntu.com");
  const cells = screen.getAllByRole("gridcell").map((cell) => cell.textContent);
  expect(cells.slice(3, 5)).toEqual(["42,5 MB/s", "56 giây"]);
  expect(cells).toHaveLength(6);
  expect(container.querySelector(".strip")).not.toBeNull();
});

it("speed and time left stay empty when there is no live progress", () => {
  row(download({ size: null }));
  expect(screen.getAllByRole("gridcell").map((cell) => cell.textContent).slice(3, 5)).toEqual(["", ""]);
});

it("time left stays empty while the engine does not know it", () => {
  row(download({ size: 20_000_000 }), { progress: { ...LIVE, left_seconds: null } });
  expect(screen.getAllByRole("gridcell")[4]).toHaveTextContent("");
});

it("a paused or failed download has a dim strip and a play button", async () => {
  for (const state of ["paused", "failed"] as const) {
    const { act, container, unmount } = row(download({ state }));
    expect(container.querySelector(".row-dim")).not.toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Tiếp tục" }));
    expect(act.resume).toHaveBeenCalledWith("d1");
    unmount();
  }
});

it("a running or queued download has a pause button", async () => {
  for (const state of ["running", "queued"] as const) {
    const { act, unmount } = row(download({ state }));
    await userEvent.click(screen.getByRole("button", { name: "Tạm dừng" }));
    expect(act.pause).toHaveBeenCalledWith("d1");
    unmount();
  }
});

it("a queued or held download has an empty track, not a moving strip", () => {
  for (const state of ["queued", "held"] as const) {
    const { container, unmount } = row(download({ state, size: null }));
    expect(container.querySelector(".strip")).toHaveAttribute("aria-hidden", "true");
    expect(container.querySelector(".strip-moving")).toBeNull();
    unmount();
  }
});

it("a held download can be started", () => {
  row(download({ state: "held" }));
  expect(screen.getByRole("button", { name: "Tiếp tục" })).toBeInTheDocument();
});

it("a finished download has no strip and saves to this device", async () => {
  const { act, container } = row(download({ state: "completed", done: 20_000_000 }));
  expect(container.querySelector(".strip")).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Tải về máy này" }));
  expect(act.saveHere).toHaveBeenCalledWith("d1");
});

it("the button with three dots asks for the menu of this download", async () => {
  const { act } = row(download());
  const dots = screen.getByRole("button", { name: "Thao tác khác" });
  expect(dots).toHaveAttribute("aria-haspopup", "menu");
  await userEvent.click(dots);
  expect(act.menu).toHaveBeenCalledWith("d1");
});

it("the checkbox toggles, with shift it asks for a range", () => {
  const { act } = row(download({ name: "a.iso" }));
  const box = screen.getByRole("checkbox", { name: "Chọn a.iso" });
  fireEvent.click(box);
  expect(act.toggle).toHaveBeenLastCalledWith("d1", false);
  fireEvent.click(box, { shiftKey: true });
  expect(act.toggle).toHaveBeenLastCalledWith("d1", true);
});

it("the selected row is marked and its box is checked", () => {
  row(download(), { selected: true });
  expect(screen.getByRole("row")).toHaveAttribute("aria-selected", "true");
  expect(screen.getByRole("checkbox")).toBeChecked();
});

it("the row the keyboard is on says so, the others do not", () => {
  const { unmount } = row(download(), { current: true });
  expect(screen.getByRole("row")).toHaveAttribute("aria-current", "true");
  unmount();
  row(download());
  expect(screen.getByRole("row")).not.toHaveAttribute("aria-current");
});

it("the button of the status asks for the fix with the id of the row", async () => {
  const { act } = row(download({ state: "failed", failure: { code: "source.link_expired", values: {} } }));
  await userEvent.click(screen.getByRole("button", { name: "Lấy link mới" }));
  expect(act.fix).toHaveBeenCalledWith("d1", "relink");
});

it("a finished download ignores live progress that arrives late", () => {
  const { container } = row(download({ state: "completed", done: 20_000_000, size: 20_000_000 }), { progress: { ...LIVE, size: 1 } });
  expect(screen.getAllByRole("gridcell")[3]).toHaveTextContent("");
  expect(container).toHaveTextContent("Đã xong · 20 MB");
});

it("is drawn again only when its own data, progress, selection or place change", () => {
  const act = actions();
  const item = download();
  const view = render(tree(item, { act }));
  const first = screen.getByRole("row");
  view.rerender(tree(item, { act }));
  expect(screen.getByRole("row")).toBe(first);
  view.rerender(tree({ ...item, done: 6_000_000 }, { act }));
  expect(screen.getByRole("row")).toBe(first);
  expect(screen.getByText("30%")).toBeInTheDocument();
});

it("full mode adds connections, parts, lane and errors; where the engine sends nothing it shows an em dash", () => {
  const act = actions();
  render(
    <LanguageProvider language="vi">
      <ListRow item={download({})} mode="full" index={0} selected={false} top={0} height={72} act={act} />
    </LanguageProvider>,
  );
  const cells = screen.getAllByRole("gridcell").map((cell) => cell.textContent);
  expect(cells.slice(5, 9)).toEqual(["\u2014", "\u2014", "\u2014", "\u2014"]);
});

it("full mode tells the code of the failure in the errors cell", () => {
  const act = actions();
  render(
    <LanguageProvider language="vi">
      <ListRow item={download({ state: "failed", failure: { code: "disk.full", values: {} } })} mode="full" index={0} selected={false} top={0} height={72} act={act} />
    </LanguageProvider>,
  );
  expect(screen.getAllByRole("gridcell")[8]).toHaveTextContent("disk.full");
});
