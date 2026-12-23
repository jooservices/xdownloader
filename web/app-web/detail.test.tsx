import { render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { expect, test } from "vitest";
import { Detail, isTab } from "../views/detail/Detail.tsx";

test("Detail links every tab of the download", () => {
  render(
    <MemoryRouter>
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
