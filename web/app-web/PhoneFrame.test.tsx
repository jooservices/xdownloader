// @vitest-environment happy-dom
import { act, cleanup, render, screen, within } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import axe from "axe-core";
import { createMemoryRouter, RouterProvider, useLocation } from "react-router";
import { LanguageProvider } from "@xdownloader/design/i18n";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { store } from "../data/store.ts";
import { PhoneFrame } from "./PhoneFrame.tsx";

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));

beforeEach(() => {
  store.setConnection("open");
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (X11; Linux x86_64) Chrome/140");
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function Where() {
  const at = useLocation();
  return <output data-testid="where">{at.pathname}</output>;
}

function open(address = "/downloads", language: "vi" | "en" = "vi") {
  const router = createMemoryRouter(
    [{ path: "*", element: <><Where /><input aria-label="typed" /><PhoneFrame /></> }],
    { initialEntries: [address] },
  );
  return render(
    <LanguageProvider language={language}>
      <RouterProvider router={router} />
    </LanguageProvider>,
  );
}

const bar = () => screen.getByRole("navigation", { name: "Đi nhanh" });
const where = () => screen.getByTestId("where").textContent;

test("AC1 the bar has the five places in the order of the picture", () => {
  open();
  expect(within(bar()).getAllByRole("button").map((b) => b.textContent)).toEqual(["Tải", "Lịch", "Thêm", "Máy", "Cài đặt"]);
  expect(within(bar()).getByRole("button", { name: "Tải" })).toHaveAttribute("aria-current", "page");
});

test("AC1 each place opens its address and is marked while it is open", async () => {
  open();
  const go = async (name: string, to: string) => {
    await userEvent.click(within(bar()).getByRole("button", { name }));
    expect(where()).toBe(to);
    expect(within(bar()).getByRole("button", { name })).toHaveAttribute("aria-current", "page");
    expect(within(bar()).getAllByRole("button").filter((b) => b.hasAttribute("aria-current"))).toHaveLength(1);
  };
  await go("Lịch", "/schedule");
  await go("Thêm", "/downloads/add");
  await go("Máy", "/devices");
  await go("Cài đặt", "/settings/general");
  await go("Tải", "/downloads");
});

test("an address that is none of the places marks nothing", () => {
  open("/setup");
  expect(within(bar()).getAllByRole("button").filter((b) => b.hasAttribute("aria-current"))).toHaveLength(0);
});

test("AC3 without the engine every place is locked and the typed text stays", async () => {
  open();
  await userEvent.type(screen.getByLabelText("typed"), "https://a.b/c");
  act(() => store.setConnection("engine_stopped"));
  for (const b of within(bar()).getAllByRole("button")) {
    expect(b).toBeDisabled();
  }
  expect(screen.getByLabelText("typed")).toHaveValue("https://a.b/c");
});

test("the words follow the language", () => {
  open("/downloads", "en");
  expect(within(screen.getByRole("navigation", { name: "Quick places" })).getAllByRole("button").map((b) => b.textContent)).toEqual(["Downloads", "Schedule", "Add", "Devices", "Settings"]);
});

test("AC4 the places are reached with Tab and Enter in reading order", async () => {
  open();
  await userEvent.tab();
  expect(screen.getByLabelText("typed")).toHaveFocus();
  await userEvent.tab();
  expect(within(bar()).getByRole("button", { name: "Tải" })).toHaveFocus();
  await userEvent.tab();
  await userEvent.keyboard("{Enter}");
  expect(where()).toBe("/schedule");
});

test("AC4 axe finds no fault in the bar", async () => {
  const { container } = open();
  const result = await axe.run(container, { runOnly: ["wcag2a", "wcag2aa", "wcag22aa"] });
  expect(result.violations).toEqual([]);
});

test("the install button asks the browser once it offers the install", async () => {
  open();
  expect(screen.queryByRole("button", { name: "Cài ứng dụng" })).toBeNull();
  const event = new Event("beforeinstallprompt", { cancelable: true });
  const prompt = vi.fn(async () => undefined);
  Object.assign(event, { prompt, userChoice: Promise.resolve({ outcome: "accepted" }) });
  act(() => void window.dispatchEvent(event));
  await userEvent.click(screen.getByRole("button", { name: "Cài ứng dụng" }));
  expect(prompt).toHaveBeenCalled();
  expect(screen.queryByRole("button", { name: "Cài ứng dụng" })).toBeNull();
});

test("on iOS the button opens a short guide that can be closed", async () => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)");
  open();
  expect(screen.queryByText("Bấm nút Chia sẻ của Safari, rồi chọn Thêm vào Màn hình chính.")).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Cài ứng dụng" }));
  expect(screen.getByText("Bấm nút Chia sẻ của Safari, rồi chọn Thêm vào Màn hình chính.")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Cài ứng dụng" }));
  expect(screen.queryByText("Bấm nút Chia sẻ của Safari, rồi chọn Thêm vào Màn hình chính.")).toBeNull();
});
