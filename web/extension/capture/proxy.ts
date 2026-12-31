type CaptureInput = {
  proxy?: {
    type: "http" | "https" | "socks4" | "socks5" | "system" | "pac";
    host?: string;
    port?: number;
    pac_url?: string;
    credential?: string;
    bypass: string[];
  };
};
type CaptureProxy = NonNullable<CaptureInput["proxy"]>;
type ProxyServer = chrome.proxy.ProxyServer;

function webUrl(link: string): URL | null {
  try {
    const url = new URL(link);
    return url.protocol === "http:" || url.protocol === "https:" ? url : null;
  } catch {
    return null;
  }
}

async function proxyPermission(): Promise<boolean> {
  const permissions = globalThis.chrome?.permissions;
  if (permissions === undefined) return false;
  try {
    return await permissions.contains({ permissions: ["proxy"] });
  } catch {
    return false;
  }
}

function serverFor(url: URL, rules: chrome.proxy.ProxyRules): ProxyServer | undefined {
  if (rules.singleProxy !== undefined) return rules.singleProxy;
  if (url.protocol === "https:") return rules.proxyForHttps ?? rules.fallbackProxy;
  return rules.proxyForHttp ?? rules.fallbackProxy;
}

function hasCredentials(server: ProxyServer): boolean {
  const fields = server as ProxyServer & { username?: unknown; password?: unknown; credential?: unknown };
  return (
    server.host.includes("@") ||
    fields.username !== undefined ||
    fields.password !== undefined ||
    fields.credential !== undefined
  );
}

function validServer(server: ProxyServer): boolean {
  return (
    server.host.length > 0 &&
    !hasCredentials(server) &&
    (server.port === undefined || (Number.isInteger(server.port) && server.port > 0 && server.port <= 65_535))
  );
}

function serverProxy(server: ProxyServer, bypass: string[]): CaptureProxy | "unknown" {
  if (!validServer(server)) return "unknown";
  const type = server.scheme ?? "http";
  if (type !== "http" && type !== "https" && type !== "socks4" && type !== "socks5") return "unknown";
  return {
    type,
    host: server.host,
    ...(server.port === undefined ? {} : { port: server.port }),
    bypass,
  };
}

function pacProxy(config: chrome.proxy.PacScript | undefined): CaptureProxy | "unknown" {
  if (config?.data !== undefined || typeof config?.url !== "string" || config.url.length === 0) return "unknown";
  let url: URL;
  try {
    url = new URL(config.url);
  } catch {
    return "unknown";
  }
  if (url.username.length > 0 || url.password.length > 0) return "unknown";
  return { type: "pac", pac_url: config.url, bypass: [] };
}

function configuredProxy(url: URL, config: chrome.proxy.ProxyConfig): CaptureProxy | "unknown" | undefined {
  if (config.mode === "direct") return undefined;
  if (config.mode === "system") return { type: "system", bypass: [] };
  if (config.mode === "pac_script") return pacProxy(config.pacScript);
  if (config.mode !== "fixed_servers") return "unknown";
  const rules = config.rules;
  if (rules === undefined) return "unknown";
  const server = serverFor(url, rules);
  if (server === undefined) return undefined;
  return serverProxy(server, rules.bypassList ?? []);
}

/** Reads the effective browser proxy for a link without exposing proxy credentials. */
export async function proxyFor(link: string): Promise<CaptureInput["proxy"] | "unknown" | undefined> {
  const url = webUrl(link);
  if (url === null) return "unknown";
  if (!(await proxyPermission())) return undefined;
  const settings = globalThis.chrome?.proxy?.settings;
  if (settings === undefined) return "unknown";
  try {
    const result = await settings.get({});
    if (result.levelOfControl === "controlled_by_other_extensions") return "unknown";
    return configuredProxy(url, result.value);
  } catch {
    return "unknown";
  }
}
