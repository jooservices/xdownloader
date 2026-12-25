// The service worker keeps only the shell: the page and its own files. The API, other sites and writes go to the network.
export const SHELL = "xd-shell-1";
const HOME = "/";
const FILES = /^\/(assets\/|icon-\d+\.png$|manifest\.webmanifest$)/;

type Waiting = { waitUntil(work: Promise<unknown>): void };
type Fetching = { request: Request; respondWith(answer: Promise<Response>): void };
type Events = { install: Waiting; activate: Waiting; fetch: Fetching };
export type Scope = {
  location: { origin: string };
  addEventListener<K extends keyof Events>(type: K, listener: (event: Events[K]) => void): void;
  skipWaiting(): Promise<void>;
  clients: { claim(): Promise<void> };
};
export type Store = Pick<CacheStorage, "open" | "keys" | "delete">;
type Net = (request: Request) => Promise<Response>;

/** What of the shell a request is: the page, one of its files, or nothing we keep. */
export function kindOf(request: { method: string; mode: string; url: string }, origin: string): "page" | "asset" | undefined {
  const url = new URL(request.url);
  if (request.method !== "GET" || url.origin !== origin || url.pathname.startsWith("/api/")) {
    return undefined;
  }
  if (request.mode === "navigate") {
    return "page";
  }
  return FILES.test(url.pathname) ? "asset" : undefined;
}

async function page(request: Request, store: Store, net: Net): Promise<Response> {
  const cache = await store.open(SHELL);
  try {
    const answer = await net(request);
    if (answer.ok) {
      await cache.put(HOME, answer.clone());
    }
    return answer;
  } catch (error) {
    const kept = await cache.match(HOME);
    if (kept === undefined) {
      throw error;
    }
    return kept;
  }
}

async function asset(request: Request, store: Store, net: Net): Promise<Response> {
  const cache = await store.open(SHELL);
  const kept = await cache.match(request);
  if (kept !== undefined) {
    return kept;
  }
  const answer = await net(request);
  if (answer.ok) {
    await cache.put(request, answer.clone());
  }
  return answer;
}

async function clean(scope: Scope, store: Store): Promise<void> {
  const names = await store.keys();
  await Promise.all(names.filter((name) => name !== SHELL).map((name) => store.delete(name)));
  await scope.clients.claim();
}

export function attach(scope: Scope, store: Store, net: Net): void {
  scope.addEventListener("install", (event) => event.waitUntil(scope.skipWaiting()));
  scope.addEventListener("activate", (event) => event.waitUntil(clean(scope, store)));
  scope.addEventListener("fetch", (event) => {
    const kind = kindOf(event.request, scope.location.origin);
    if (kind !== undefined) {
      event.respondWith((kind === "page" ? page : asset)(event.request, store, net));
    }
  });
}

attach(self as unknown as Scope, globalThis.caches, fetch.bind(self));
