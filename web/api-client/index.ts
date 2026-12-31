import createClient, { type Middleware } from "openapi-fetch";
import type { paths } from "./schema.ts";

export { preferencesAccentValues, preferencesToolbarValues } from "./schema.ts";

export class ProblemError extends Error {
  readonly code: string;
  readonly values: Record<string, string>;
  readonly status: number;

  constructor(code: string, values: Record<string, string>, status: number) {
    super(code);
    this.name = "ProblemError";
    this.code = code;
    this.values = values;
    this.status = status;
  }
}

const PROBLEM_TYPE = "application/problem+json";

function isProblem(body: unknown): body is { code: string; values?: Record<string, string>; status?: number } {
  return typeof body === "object" && body !== null && typeof (body as { code?: unknown }).code === "string";
}

const problems: Middleware = {
  async onResponse({ response }) {
    if (response.ok || !response.headers.get("content-type")?.startsWith(PROBLEM_TYPE)) {
      return undefined;
    }
    const body: unknown = await response.clone().json().catch(() => null);
    if (!isProblem(body)) {
      return undefined;
    }
    throw new ProblemError(body.code, body.values ?? {}, body.status ?? response.status);
  },
};

export const api = createClient<paths>({ baseUrl: "/api/v1" });
api.use(problems);
