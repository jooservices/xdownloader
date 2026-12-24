import { render, screen } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import { LanguageProvider } from "@xdownloader/design/i18n";
import { expect, it, vi } from "vitest";
import { OfflineBanner, type Lost } from "./OfflineBanner.tsx";

function show(state: Lost, onRetry = vi.fn()) {
  render(
    <LanguageProvider language="vi">
      <OfflineBanner state={state} onRetry={onRetry} />
    </LanguageProvider>,
  );
  return onRetry;
}

it("says the engine does not answer and keeps the typed text promise", () => {
  show("engine_stopped");
  expect(screen.getByRole("alert")).toHaveTextContent("Mất kết nối");
  expect(screen.getByRole("alert")).toHaveTextContent("Những gì bạn nhập vẫn còn");
});

it("has its own words for every state", () => {
  const titles: Record<Lost, string> = {
    offline: "Không có mạng",
    engine_stopped: "Mất kết nối",
    signed_out: "Đã đăng xuất",
    other_version: "Engine đã đổi phiên bản",
  };
  for (const state of Object.keys(titles) as Lost[]) {
    const { unmount } = render(
      <LanguageProvider language="vi">
        <OfflineBanner state={state} onRetry={() => undefined} />
      </LanguageProvider>,
    );
    expect(screen.getByRole("alert")).toHaveTextContent(titles[state]);
    unmount();
  }
});

it("tries at once when the button is pressed", async () => {
  const retry = show("offline");
  await userEvent.click(screen.getByRole("button", { name: "Nối lại ngay" }));
  expect(retry).toHaveBeenCalledTimes(1);
});
