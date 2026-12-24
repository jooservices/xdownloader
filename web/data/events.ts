import workerFile from "./events.worker.ts?worker&url";
import { BUILD_VERSION, createFeed, type Feed, type Message, type Up } from "./feed.ts";
import { store, type Connection, type Event, type Store } from "./store.ts";

// A link carries messages between this tab and whoever reads the event stream.
export type Link = { send(m: Up): void; listen(fn: (m: Message) => void): void };
export type Page = { online(): boolean; on(fn: (online: boolean) => void): void };
type Kind = Event["kind"];

export function workerLink(Shared: typeof SharedWorker): Link {
  const { port } = new Shared(new URL(workerFile, globalThis.location.href), { type: "module", name: "xd-events" });
  return {
    send: (m) => port.postMessage(m),
    listen(fn) {
      port.onmessage = ({ data }) => fn(data as Message);
      port.start();
    },
  };
}

type Leader = { Channel: typeof BroadcastChannel; locks: Pick<LockManager, "request"> };

// Without a shared worker the tab that gets the lock reads the stream and tells the others over a channel.
export function leaderLink(env: Leader): Link {
  const channel = new env.Channel("xd-events");
  let feed: Feed | undefined;
  let seen: number | undefined;
  let deliver: (m: Message) => void = () => undefined;

  function take(m: Message): void {
    seen = m.t === "event" ? m.id : seen;
    deliver(m);
  }

  function handle(m: Up): boolean {
    if (feed === undefined) {
      return false;
    }
    if (m.t === "retry") {
      feed.retry();
    } else {
      take({ t: "state", state: feed.state() });
      channel.postMessage({ t: "state", state: feed.state() });
    }
    return true;
  }

  channel.onmessage = ({ data }: { data: Message | Up }) => {
    if (data.t === "retry" || data.t === "hello") {
      handle(data);
    } else {
      take(data);
    }
  };
  void env.locks.request("xd-events-leader", () => {
    const send = (m: Message) => (channel.postMessage(m), take(m));
    feed = createFeed({ send, lastId: seen, version: BUILD_VERSION });
    feed.start();
    return new Promise<void>(() => undefined);
  });
  return {
    send: (m) => void (handle(m) || channel.postMessage(m)),
    listen: (fn) => void (deliver = fn),
  };
}

export function pickLink(g: { SharedWorker?: typeof SharedWorker; BroadcastChannel: typeof BroadcastChannel; navigator: { locks: Pick<LockManager, "request"> } }): Link {
  return g.SharedWorker === undefined ? leaderLink({ Channel: g.BroadcastChannel, locks: g.navigator.locks }) : workerLink(g.SharedWorker);
}

// What a tab does with the messages: keep the store current and tell the people who subscribed.
export function createClient(link: Link, target: Store, page: Page) {
  const subscribers = new Set<{ kinds: Kind[]; fn: (e: Event) => void }>();
  let feedState: Connection = "open";
  let started = false;

  function publish(): void {
    target.setConnection(page.online() ? feedState : "offline");
  }

  function receive(m: Message): void {
    if (m.t === "event") {
      void target.apply(m.event);
      subscribers.forEach((s) => s.kinds.includes(m.event.kind) && s.fn(m.event));
    } else if (m.t === "progress") {
      target.setProgress(m.items);
    } else if (m.t === "state") {
      feedState = m.state;
      publish();
    } else {
      void target.reloadAll();
    }
  }

  link.listen(receive);
  page.on((online) => {
    publish();
    if (online) {
      link.send({ t: "retry" });
    }
  });

  return {
    start(): void {
      if (!started) {
        started = true;
        publish();
        link.send({ t: "hello" });
        void target.reloadAll();
      }
    },
    retry: () => link.send({ t: "retry" }),
    subscribe(kinds: Kind[], fn: (e: Event) => void): () => void {
      const entry = { kinds, fn };
      subscribers.add(entry);
      return () => void subscribers.delete(entry);
    },
  };
}

export type Client = ReturnType<typeof createClient>;

const browser: Page = {
  online: () => navigator.onLine,
  on(fn) {
    addEventListener("online", () => fn(true));
    addEventListener("offline", () => fn(false));
  },
};

let shared: Client | undefined;

export function getClient(): Client {
  shared ??= createClient(pickLink(globalThis), store, browser);
  return shared;
}

export function subscribe(kinds: Event["kind"][], fn: (e: Event) => void): () => void {
  const client = getClient();
  client.start();
  return client.subscribe(kinds, fn);
}
