/**
 * A `chrome` with the sample data of the design file, so that the popup of V69 opens as a plain page:
 * the same four missed links and the same capture policy as the design, and an engine that always answers.
 */
interface Message {
  type?: string;
  id?: number;
  method?: string;
  path?: string;
  body?: Record<string, unknown>;
}

const POLICY = {
  enabled: true,
  types: ["zip"],
  min_bytes: 512_000,
  skip_sites: ["bank.test"],
  hidden_button_sites: [],
  bypass_key: "alt",
  private_windows: false,
  take_inline: false,
  clipboard: false,
  update_rules: false,
  site_rules: [],
  revision: 7,
};

const MISSES = [
  { at: "2026-12-31T00:02:00.000Z", link: "https://files.test/check.zip", page: "https://files.test/", name: "tai-lieu.zip", site: "files.test", reason: "human_check" },
  { at: "2026-12-31T00:01:00.000Z", link: "https://bank.test/invoice.pdf", page: "https://bank.test/", name: "hoa-don-12.pdf", site: "bank.test", reason: "site" },
  { at: "2026-12-31T00:00:00.000Z", link: "https://files.test/icon.zip", page: "https://files.test/", name: "icon.zip", site: "files.test", reason: "small" },
  { at: "2026-12-30T23:59:00.000Z", link: "https://files.test/report.docx", page: "https://files.test/", name: "bao-cao.docx", site: "files.test", reason: "key" },
];

function answer(message: Message, policy: { revision: number }): unknown {
  switch (`${message.method ?? ""} ${message.path ?? ""}`) {
    case "GET /capture-policy": return policy;
    case "GET /captures/missed?minutes=10": return MISSES;
    case "PATCH /capture-policy": return { ...policy, ...message.body, revision: policy.revision + 1 };
    default: return {};
  }
}

function connect(): unknown {
  const listeners: Array<(message: unknown) => void> = [];
  const say = (message: unknown): void => listeners.forEach((listener) => listener(message));
  return {
    onMessage: { addListener: (listener: (message: unknown) => void): void => void listeners.push(listener) },
    onDisconnect: { addListener: (): void => undefined },
    postMessage: (message: Message): void => {
      if (message.type === "hello") queueMicrotask(() => say({ type: "hello", version: 1, engine: "sample", port: 17480 }));
      if (message.type === "call") queueMicrotask(() => say({ type: "reply", id: message.id, status: 200, body: answer(message, POLICY) }));
    },
  };
}

const sample = {
  runtime: { connectNative: connect, sendMessage: async () => ({ origin: "http://127.0.0.1:17480" }), openOptionsPage: async () => undefined },
  tabs: { query: async () => [{ id: 4, url: "https://bank.test/inbox", incognito: false }], create: async () => ({ id: 8 }) },
  storage: {
    session: { get: async () => ({}) },
    local: { get: async () => ({}), set: async () => undefined },
    onChanged: { addListener: (): void => undefined },
  },
  i18n: { getUILanguage: () => new URLSearchParams(window.location.search).get("lang") ?? "vi" },
};

Object.defineProperty(window, "chrome", { configurable: true, value: sample });
