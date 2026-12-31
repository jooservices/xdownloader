import { render, screen } from "@testing-library/react";
import { userEvent } from "@testing-library/user-event";
import { LanguageProvider } from "@xdownloader/design/i18n";
import { expect, it, vi } from "vitest";
import { download } from "./fixtures.ts";
import { RowStatus } from "./RowStatus.tsx";
import type { Download, Progress } from "./types.ts";

const LIVE: Progress = { id: "d1", done: 3_600_000_000, size: 5_900_000_000, bytes_per_sec: 41_400_000, left_seconds: 57 };

function line(item: Download, progress?: Progress, language: "vi" | "en" = "vi", onFix = vi.fn()) {
  const view = render(
    <LanguageProvider language={language}>
      <RowStatus item={item} {...(progress ? { progress } : {})} onFix={onFix} />
    </LanguageProvider>,
  );
  return { ...view, onFix };
}

it("a running download shows percent, bytes and, for a narrow screen, speed and time left", () => {
  const { container } = line(download({ done: 0, size: 100 }), LIVE);
  expect(container.querySelector("strong")).toHaveTextContent("61%");
  expect(container.querySelector(".when-wide")).toHaveTextContent("3,6 GB / 5,9 GB");
  expect(container.querySelector(".when-narrow")).toHaveTextContent("41,4 MB/s · còn 57 giây");
});

it("a running download without progress or time left shows less", () => {
  const first = line(download({ done: 1_000_000, size: 4_000_000 }));
  expect(first.container.querySelector(".when-narrow")).toBeNull();
  first.unmount();
  const second = line(download(), { ...LIVE, left_seconds: null });
  expect(second.container.querySelector(".when-narrow")).toHaveTextContent(/^41,4 MB\/s$/);
});

it("a size that is not known shows the bytes and no percent", () => {
  const { container } = line(download({ size: null, done: 5_000_000 }));
  expect(container).toHaveTextContent("5 MB");
  expect(container.textContent).not.toContain("%");
  expect(container.textContent).not.toContain("/");
});

it("the live size wins over the stored one, and size 0 gives no percent", () => {
  const { container } = line(download({ size: 10 }), { ...LIVE, size: 0, done: 0 });
  expect(container.textContent).not.toContain("%");
});

it("a paused download tells percent and bytes", () => {
  const { container } = line(download({ state: "paused", done: 3_900_000, size: 12_400_000 }));
  expect(container).toHaveTextContent("Đã tạm dừng · 31% · 3,9 MB / 12,4 MB");
});

it("a paused download of unknown size tells the bytes only", () => {
  const { container } = line(download({ state: "paused", done: 3_900_000, size: null }));
  expect(container).toHaveTextContent(/^Đã tạm dừng · 3,9 MB$/);
});

it("a finished download says so, and says more when the content was checked", () => {
  const plain = line(download({ state: "completed", size: null }));
  expect(plain.container).toHaveTextContent(/^Đã xong$/);
  plain.unmount();
  const checked = line(download({ state: "completed", verified: "matched" }), LIVE);
  expect(checked.container).toHaveTextContent("Đã xong, đúng nội dung · 20 MB");
  expect(checked.container.textContent).not.toContain("%");
});

it("a finished download shows its size after a dot", () => {
  expect(line(download({ state: "completed", size: 104_900_000 })).container).toHaveTextContent(/^Đã xong · 104,9 MB$/);
});

it("a queued download waits, a held one without a reason waits too", () => {
  const queued = line(download({ state: "queued" }));
  expect(queued.container).toHaveTextContent("Đang chờ đến lượt");
  queued.unmount();
  expect(line(download({ state: "held" })).container).toHaveTextContent("Đang chờ đến lượt");
});

it("a failed download with an expired link offers a new link", async () => {
  const item = download({ state: "failed", failure: { code: "source.link_expired", values: {} } });
  const { container, onFix } = line(item);
  expect(container).toHaveTextContent("Link đã hết hạn");
  await userEvent.click(screen.getByRole("button", { name: "Lấy link mới" }));
  expect(onFix).toHaveBeenCalledWith("relink");
});

it("a full disk tells how much is missing and offers another folder", async () => {
  const item = download({ state: "failed", failure: { code: "disk.full", values: { missing_bytes: "71300000000" } } });
  const { container, onFix } = line(item);
  expect(container).toHaveTextContent("Ổ đĩa thiếu 71,3 GB");
  await userEvent.click(screen.getByRole("button", { name: "Đổi thư mục" }));
  expect(onFix).toHaveBeenCalledWith("choose_folder");
});

it("a full disk without the missing size still reads", () => {
  const item = download({ state: "failed", failure: { code: "disk.full", values: {} } });
  expect(line(item).container).toHaveTextContent("Ổ đĩa thiếu 0 B");
});

it("a download held for the consent of the user offers to approve", async () => {
  const item = download({ state: "held", hold: { code: "assist.needs_consent", values: {} } });
  const { container, onFix } = line(item);
  expect(container).toHaveTextContent("AI thêm, chờ bạn đồng ý");
  await userEvent.click(screen.getByRole("button", { name: "Đồng ý tải" }));
  expect(onFix).toHaveBeenCalledWith("approve");
});

it("a download held for a human check offers to open the check", async () => {
  const item = download({ state: "held", hold: { code: "source.human_check", values: {} } });
  const { container, onFix } = line(item);
  expect(container).toHaveTextContent("Chờ bạn xác nhận là người");
  await userEvent.click(screen.getByRole("button", { name: "Mở để xác minh" }));
  expect(onFix).toHaveBeenCalledWith("verify");
});

it("a code without a sentence shows the code and no button", () => {
  const failed = line(download({ state: "failed", failure: { code: "x.y", values: {} } }), undefined, "en");
  expect(failed.container).toHaveTextContent("Error: x.y");
  expect(screen.queryByRole("button")).toBeNull();
  failed.unmount();
  const held = line(download({ state: "held", hold: { code: "x.z", values: {} } }), undefined, "en");
  expect(held.container).toHaveTextContent("Held: x.z");
  expect(screen.queryByRole("button")).toBeNull();
});

it("a failed download without a reason says it failed", () => {
  expect(line(download({ state: "failed" }), undefined, "en").container).toHaveTextContent("Failed");
});
