import { render, screen, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import { LanguageProvider } from "@xdownloader/design/i18n";
import { expect, it, vi } from "vitest";
import { SideList, type Place } from "./SideList.tsx";

const counts = { all: 12, running: 3, queued: 4, paused: 1, completed: 4, attention: 2 };

function side(over: Partial<Parameters<typeof SideList>[0]> = {}, language: "vi" | "en" = "vi") {
  const onGo = vi.fn();
  const onMode = vi.fn();
  const props = {
    counts,
    filters: [{ id: "f1", name: "Từ Blender" }],
    pages: [{ id: "schedule", label: "Lịch tải" }],
    active: { group: "status", id: "all" } as Place | undefined,
    mode: "simple" as const,
    disabled: false,
    onGo,
    onMode,
    ...over,
  };
  render(
    <LanguageProvider language={language}>
      <SideList {...props} />
    </LanguageProvider>,
  );
  return { onGo, onMode };
}

it("lists the six states with their counts in reading order", () => {
  side();
  const status = screen.getByRole("region", { name: "Trạng thái" });
  const names = within(status).getAllByRole("button").map((b) => b.textContent);
  expect(names).toEqual(["Tất cả12", "Đang tải3", "Đang chờ4", "Tạm dừng1", "Hoàn tất4", "Cần xem2"]);
});

it("shows no number at all while the counts are unknown", () => {
  side({ counts: undefined });
  const status = screen.getByRole("region", { name: "Trạng thái" });
  expect(status.textContent).not.toMatch(/\d/);
  expect(status.querySelector(".side-count")).toBeNull();
});

it("shows a real zero once the engine has said so", () => {
  side({ counts: { ...counts, paused: 0, attention: 0 } });
  expect(screen.getByRole("button", { name: /Tạm dừng/ })).toHaveTextContent("Tạm dừng0");
});

it("marks only the open entry and highlights attention when above zero", () => {
  side({ active: { group: "status", id: "running" } });
  expect(screen.getByRole("button", { name: /Đang tải/ })).toHaveAttribute("aria-current", "page");
  expect(screen.getByRole("button", { name: /Tất cả/ })).not.toHaveAttribute("aria-current");
  expect(screen.getByRole("button", { name: /Cần xem/ }).querySelector(".side-count-alert")).not.toBeNull();
  expect(screen.getByRole("button", { name: /Tạm dừng/ }).querySelector(".side-count-alert")).toBeNull();
});

it("does not mark an entry when nothing is open", () => {
  side({ active: undefined });
  expect(document.querySelector("[aria-current]")).toBeNull();
});

it("reports the place that was chosen", async () => {
  const { onGo } = side();
  await userEvent.click(screen.getByRole("button", { name: /Đang chờ/ }));
  await userEvent.click(screen.getByRole("button", { name: "Từ Blender" }));
  await userEvent.click(screen.getByRole("button", { name: "Lịch tải" }));
  expect(onGo.mock.calls.map(([place]) => place)).toEqual([
    { group: "status", id: "queued" },
    { group: "filter", id: "f1" },
    { group: "page", id: "schedule" },
  ]);
});

it("marks an open saved filter and an open page", () => {
  side({ active: { group: "filter", id: "f1" } });
  expect(screen.getByRole("button", { name: "Từ Blender" })).toHaveAttribute("aria-current", "page");
  expect(screen.getByRole("button", { name: "Lịch tải" })).not.toHaveAttribute("aria-current");
});

it("leaves out the filter and page sections when there are none", () => {
  side({ filters: [], pages: [] });
  expect(screen.queryByRole("region", { name: "Bộ lọc của tôi" })).toBeNull();
  expect(screen.queryByRole("region", { name: "Khác" })).toBeNull();
});

it("switches between simple and full and shows the current one", async () => {
  const { onMode } = side({ mode: "full" });
  expect(screen.getByRole("button", { name: "Đầy đủ" })).toHaveAttribute("aria-pressed", "true");
  expect(screen.getByRole("button", { name: "Đơn giản" })).toHaveAttribute("aria-pressed", "false");
  await userEvent.click(screen.getByRole("button", { name: "Đơn giản" }));
  expect(onMode).toHaveBeenCalledWith("simple");
});

it("locks every button while disabled", () => {
  side({ disabled: true });
  for (const button of screen.getAllByRole("button")) {
    expect(button).toBeDisabled();
  }
});

it("speaks English when asked", () => {
  side({}, "en");
  expect(screen.getByRole("region", { name: "Status" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Simple" })).toBeInTheDocument();
});

it("formats a big count with the digits of the language", () => {
  side({ counts: { ...counts, all: 12345 } });
  expect(screen.getByRole("button", { name: /Tất cả/ })).toHaveTextContent("12.345");
});
