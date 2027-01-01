import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { JSX } from "react";
import { createCategory, deleteCategory, deleteTag, updateCategory, useCategoryBoard, useTagBoard, type Category } from "./categories.ts";
import { replyJson, replyProblem } from "./testkit.ts";
import { store } from "./store.ts";

vi.mock("./events.ts", () => ({ getClient: () => ({ start: () => () => undefined, retry: () => undefined }) }));

const initialCategories: Category[] = [
  { id: "cat_video", name: "Video", extensions: ["mkv"], sites: ["media.xiph.org"], root: "root_1", pattern: "{loại}/{năm}-{tháng}", position: 0 },
];
const initialTags = [{ name: "Linux", count: 3 }];
type Handler = (request: Request) => Response | Promise<Response>;
let handlers: Record<string, Handler>;
let sent: { method: string; path: string; body?: unknown }[];
let categories: Category[];
let tags: typeof initialTags;

function engine(): void {
  categories = initialCategories.map((item) => ({ ...item }));
  tags = initialTags.map((item) => ({ ...item }));
  handlers = {
    "GET /api/v1/categories": () => replyJson(categories),
    "GET /api/v1/tags": () => replyJson(tags),
    "POST /api/v1/categories": async (request) => {
      const body = await request.json();
      categories.push({ id: "cat_new", ...(body as Omit<Category, "id">) });
      return replyJson(categories.at(-1), 201);
    },
    "PATCH /api/v1/categories/cat_video": async (request) => {
      const body = await request.json();
      categories[0] = { ...categories[0]!, ...(body as Partial<Category>) };
      return replyJson(categories[0]);
    },
    "DELETE /api/v1/categories/cat_video": () => (categories.splice(0, 1), new Response(null, { status: 204 })),
    "DELETE /api/v1/tags/Linux": () => (tags.splice(0, 1), new Response(null, { status: 204 })),
  };
  sent = [];
  store.setConnection("open");
  vi.stubGlobal("fetch", async (request: Request) => {
    const path = new URL(request.url).pathname;
    const entry: { method: string; path: string; body?: unknown } = { method: request.method, path };
    if (request.method !== "GET" && request.method !== "DELETE") entry.body = await request.clone().json();
    sent.push(entry);
    const handler = handlers[`${request.method} ${path}`];
    return handler === undefined ? replyProblem(404, "test.missing") : handler(request);
  });
}

function Probe(): JSX.Element {
  const board = useCategoryBoard();
  const tagBoard = useTagBoard();
  return (
    <>
      <button onClick={() => { board.reload(); tagBoard.reload(); }}>
        {board.status}:{board.categories.map((item) => item.id).join(",")}:{tagBoard.status}:{tagBoard.tags.map((item) => item.name).join(",")}
      </button>
    </>
  );
}

beforeEach(() => engine());
afterEach(() => {
  cleanup();
  store.setConnection("open");
  vi.unstubAllGlobals();
});

test("AC1 categories and tags are read from the engine", async () => {
  render(<Probe />);
  await waitFor(() => expect(screen.getByRole("button").textContent).toBe("ready:cat_video:ready:Linux"));
  expect(sent.slice(0, 2)).toEqual([
    { method: "GET", path: "/api/v1/categories" },
    { method: "GET", path: "/api/v1/tags" },
  ]);
});

test("the lists wait while offline, read when online, and reload on request", async () => {
  store.setConnection("offline");
  render(<Probe />);
  expect(screen.getByRole("button").textContent).toBe("loading::loading:");
  act(() => store.setConnection("open"));
  await waitFor(() => expect(screen.getByRole("button").textContent).toBe("ready:cat_video:ready:Linux"));
  categories.push({ id: "cat_2", name: "Audio", extensions: [], sites: [], root: "root_1", pattern: "{loại}", position: 1 });
  tags.push({ name: "3D", count: 1 });
  act(() => screen.getByRole("button").click());
  await waitFor(() => expect(screen.getByRole("button").textContent).toBe("ready:cat_video,cat_2:ready:Linux,3D"));
});

test("a list read failure is visible in its status and keeps rows already read", async () => {
  render(<Probe />);
  await waitFor(() => expect(screen.getByRole("button").textContent).toContain("ready:cat_video:ready:Linux"));
  handlers["GET /api/v1/categories"] = () => Promise.reject(new TypeError("unreachable"));
  handlers["GET /api/v1/tags"] = () => replyProblem(503, "engine.unreachable");
  act(() => screen.getByRole("button").click());
  await waitFor(() => expect(screen.getByRole("button").textContent).toBe("failed:cat_video:failed:Linux"));
});

test("an empty successful reply gives an empty ready list", async () => {
  handlers["GET /api/v1/categories"] = () => new Response(null, { status: 204 });
  handlers["GET /api/v1/tags"] = () => new Response(null, { status: 204 });
  render(<Probe />);
  await waitFor(() => expect(screen.getByRole("button").textContent).toBe("ready::ready:"));
});

test("category create, update, and delete use the specified API operations", async () => {
  const input = { name: "Video", extensions: ["mkv"], sites: ["media.xiph.org"], root: "root_1", pattern: "{loại}", position: 2 };
  expect(await createCategory(input)).toEqual({ kind: "saved" });
  expect(await updateCategory("cat_video", { pattern: "{loại}/{năm}" })).toEqual({ kind: "saved" });
  expect(await deleteCategory("cat_video")).toEqual({ kind: "saved" });
  expect(sent).toEqual([
    { method: "POST", path: "/api/v1/categories", body: input },
    { method: "PATCH", path: "/api/v1/categories/cat_video", body: { pattern: "{loại}/{năm}" } },
    { method: "DELETE", path: "/api/v1/categories/cat_video" },
  ]);
});

test("category and tag refusals keep their API problem codes", async () => {
  handlers["POST /api/v1/categories"] = () => replyProblem(422, "category.invalid");
  handlers["PATCH /api/v1/categories/cat_video"] = () => replyProblem(404, "category.missing");
  handlers["DELETE /api/v1/categories/cat_video"] = () => replyProblem(409, "category.last");
  handlers["DELETE /api/v1/tags/Linux"] = () => replyProblem(404, "tag.missing");
  expect(await createCategory({ name: "", extensions: [], sites: [], root: "", pattern: "", position: 0 })).toEqual({ kind: "failed", code: "category.invalid" });
  expect(await updateCategory("cat_video", { name: "Missing" })).toEqual({ kind: "failed", code: "category.missing" });
  expect(await deleteCategory("cat_video")).toEqual({ kind: "failed", code: "category.last" });
  expect(await deleteTag("Linux")).toEqual({ kind: "failed", code: "tag.missing" });
});

test("non-problem failures report an unavailable engine", async () => {
  handlers["DELETE /api/v1/tags/Linux"] = () => Promise.reject(new TypeError("unreachable"));
  expect(await deleteTag("Linux")).toEqual({ kind: "failed", code: "engine.unreachable" });
  handlers["DELETE /api/v1/tags/Linux"] = () => new Response(null, { status: 503 });
  expect(await deleteTag("Linux")).toEqual({ kind: "failed", code: "answer.empty" });
});

test("a refusal with values keeps the values", async () => {
  handlers["POST /api/v1/categories"] = () => replyProblem(422, "category.invalid", { field: "name" });
  expect(await createCategory({ name: "", extensions: [], sites: [], root: "", pattern: "", position: 0 })).toEqual({ kind: "failed", code: "category.invalid", values: { field: "name" } });
});
