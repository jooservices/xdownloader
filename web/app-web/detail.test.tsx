import { render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { store } from "../data/store.ts";
import { download, startEngine, stubRequest } from "../data/testkit.ts";
import { Detail, isTab } from "../views/detail/Detail.tsx";

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

beforeEach(() => {
  const engine = startEngine();
  engine.downloads.set("dl_7", download("dl_7", 1, { name: "file.zip", kind: "archive" }));
});

afterEach(() => {
  vi.restoreAllMocks();
  void store.apply({ kind: "removed", id: "dl_7" });
});

test("Detail links every tab of the download", () => {
  render(
    <MemoryRouter initialEntries={["/downloads/dl_7/overview"]}>
      <Detail id="dl_7" tab="overview" />
    </MemoryRouter>,
  );
  const hrefs = screen.getAllByRole("link").map((link) => link.getAttribute("href"));
  expect(hrefs).toEqual(
    ["overview", "connections", "log", "preview", "torrent"].map((tab) => `/downloads/dl_7/${tab}`),
  );
});

test("isTab accepts only the five tabs", () => {
  expect(isTab("torrent")).toBe(true);
  expect(isTab("other")).toBe(false);
  expect(isTab(undefined)).toBe(false);
});
