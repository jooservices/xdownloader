import { expect, test } from "vitest";

test("the worker file serves the shared worker scope", async () => {
  const scope = globalThis as unknown as { onconnect?: unknown };
  await import("./events.worker.ts");
  expect(scope.onconnect).toBeTypeOf("function");
});
