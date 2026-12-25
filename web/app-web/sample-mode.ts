import { sampleResponse } from "./sample-data.ts";

export type SampleRuntime = {
  location: { origin: string };
  fetch: typeof fetch;
};

function requestOf(input: RequestInfo | URL, init: RequestInit | undefined, origin: string): Request {
  return input instanceof Request ? new Request(input, init) : new Request(new URL(input.toString(), origin), init);
}

export function createSampleFetch(origin: string): typeof fetch {
  const appOrigin = new URL(origin).origin;
  return async (input, init) => {
    const request = requestOf(input, init, appOrigin);
    const url = new URL(request.url);
    if (url.origin !== appOrigin) {
      throw new TypeError("sample mode refuses off-origin requests");
    }
    if (!url.pathname.startsWith("/api/v1/")) {
      throw new TypeError("sample mode only serves the local API");
    }
    return sampleResponse(request);
  };
}

export function installSampleData(runtime: SampleRuntime): void {
  runtime.fetch = createSampleFetch(runtime.location.origin);
  Object.defineProperty(runtime, "SharedWorker", { configurable: true, value: undefined });
}
