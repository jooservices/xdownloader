import { expect, test, vi } from "vitest";

// openapi-fetch keeps the Request class it finds when the client is made, and Node needs a full address.
const BodyRequest = Request;
vi.stubGlobal(
  "Request",
  class extends BodyRequest {
    constructor(input: RequestInfo | URL, init?: RequestInit) {
      super(typeof input === "string" ? new URL(input, "http://engine.test") : input, init);
    }
  },
);
const { ProblemError, api } = await import("./index.ts");

function answer(status: number, type: string, body: string): Response {
  return new Response(body, { status, headers: { "content-type": type } });
}

function problem(status: number, body: unknown): Response {
  return answer(status, "application/problem+json", JSON.stringify(body));
}

async function call(response: Response): Promise<unknown> {
  const seen: string[] = [];
  const reply = await api.GET("/health", {
    fetch: async (request) => {
      seen.push(new URL(request.url).pathname);
      return response;
    },
  });
  expect(seen).toEqual(["/api/v1/health"]);
  return reply;
}

test("a good answer comes back as data", async () => {
  const reply = await call(answer(200, "application/json", JSON.stringify({ status: "ok" })));
  expect(reply).toMatchObject({ data: { status: "ok" } });
});

test("a problem answer becomes one ProblemError", async () => {
  const failure = call(problem(409, { type: "about:blank", status: 409, code: "download.completed", values: { id: "7" }, request_id: "r1" }));
  await expect(failure).rejects.toBeInstanceOf(ProblemError);
  await expect(failure).rejects.toMatchObject({
    name: "ProblemError",
    message: "download.completed",
    code: "download.completed",
    values: { id: "7" },
    status: 409,
  });
});

test("a problem without values and status uses empty values and the http status", async () => {
  await expect(call(problem(503, { code: "store.busy" }))).rejects.toMatchObject({
    code: "store.busy",
    values: {},
    status: 503,
  });
});

test("a failure that is no problem document is left alone", async () => {
  const text = await call(answer(502, "text/html", "<p>bad gateway</p>"));
  expect(text).toMatchObject({ error: "<p>bad gateway</p>" });
  const noType = await call(new Response(null, { status: 500 }));
  expect(noType).toMatchObject({ response: { status: 500 } });
});

test("a problem content type with a broken or foreign body is left alone", async () => {
  expect(await call(answer(500, "application/problem+json", "{broken"))).toMatchObject({ response: { status: 500 } });
  expect(await call(problem(500, "text"))).toMatchObject({ response: { status: 500 } });
  expect(await call(problem(500, null))).toMatchObject({ response: { status: 500 } });
  expect(await call(problem(500, { code: 5 }))).toMatchObject({ response: { status: 500 } });
});
