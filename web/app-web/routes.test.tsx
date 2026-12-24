// @vitest-environment happy-dom
import { cleanup, render, screen } from "@testing-library/react";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { replyJson, startEngine, stubRequest } from "../data/testkit.ts";
import { Providers } from "./providers.tsx";
import { buildRoutes, routes } from "./routes.tsx";

vi.mock("../data/events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();

// The list is the page of /downloads: it asks an engine that has no download.
beforeEach(() => {
  startEngine().listing(() => replyJson({ items: [], next: null, total: 0 }));
});

afterEach(cleanup);

function open(address: string, table = routes) {
  const router = createMemoryRouter(table, { initialEntries: [address] });
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return router;
}

test("AC1 every address of the table opens", () => {
  for (const address of ["/downloads", "/settings/general", "/setup", "/sign-in", "/downloads/dl_1/log"]) {
    const router = open(address);
    expect(router.state.location.pathname).toBe(address);
    cleanup();
  }
});

test("AC1 the detail page shows its title and the tabs", () => {
  open("/downloads/dl_1/log");
  expect(screen.getByRole("heading", { name: "xDownloader" })).toBeTruthy();
  expect(screen.getAllByRole("link")).toHaveLength(5);
  expect(screen.getByRole("tabpanel").getAttribute("data-tab")).toBe("log");
  expect(screen.getByRole("tabpanel").textContent).toBe("");
});

test("AC1 every entry of pages gets a route", () => {
  const router = open("/extra", buildRoutes([{ id: "extra", path: "/extra", title: "app.title", advanced: false }]));
  expect(router.state.location.pathname).toBe("/extra");
});

test("AC2 an unknown address leads to the list", async () => {
  const router = open("/nothing/here");
  expect(router.state.location.pathname).toBe("/downloads");
  expect(await screen.findByText("Chưa có file nào")).toBeTruthy();
});

test("AC2 the root and an unknown tab lead to the list", () => {
  expect(open("/").state.location.pathname).toBe("/downloads");
  cleanup();
  expect(open("/downloads/dl_1/nothing").state.location.pathname).toBe("/downloads");
});
