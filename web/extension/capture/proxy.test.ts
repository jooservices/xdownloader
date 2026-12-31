import { afterEach, describe, expect, it, vi } from "vitest";
import { proxyFor } from "./proxy.ts";

afterEach(() => {
  vi.unstubAllGlobals();
});

function browser(
  value: unknown,
  options: {
    levelOfControl?: string;
    error?: boolean;
    permission?: boolean;
    permissionError?: boolean;
    missingSettings?: boolean;
  } = {},
) {
  const contains = vi.fn(async () => {
    if (options.permissionError) throw new Error("permission lookup failed");
    return options.permission ?? true;
  });
  const get = vi.fn(async () => {
    if (options.error) throw new Error("proxy settings unavailable");
    return {
      levelOfControl: options.levelOfControl ?? "controllable_by_this_extension",
      value,
    };
  });
  vi.stubGlobal("chrome", {
    permissions: { contains },
    ...(options.missingSettings ? {} : { proxy: { settings: { get } } }),
  });
  return { contains, get };
}

describe("proxyFor", () => {
  it("omits proxy when the optional permission has not been granted", async () => {
    const api = browser({ mode: "fixed_servers", rules: { singleProxy: { host: "proxy.test", port: 8080 } } }, { permission: false });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBeUndefined();
    expect(api.contains).toHaveBeenCalledWith({ permissions: ["proxy"] });
    expect(api.get).not.toHaveBeenCalled();
  });

  it("treats failed permission lookup as not granted", async () => {
    const api = browser({ mode: "system" }, { permissionError: true });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBeUndefined();
    expect(api.get).not.toHaveBeenCalled();
  });

  it("returns unknown when permission is granted but proxy settings are missing", async () => {
    const api = browser({ mode: "fixed_servers" }, { missingSettings: true });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBe("unknown");
    expect(api.contains).toHaveBeenCalledWith({ permissions: ["proxy"] });
  });

  it("returns no proxy for direct browser connections", async () => {
    browser({ mode: "direct" });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBeUndefined();
  });

  it("passes through the browser system proxy", async () => {
    browser({ mode: "system" });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toEqual({ type: "system", bypass: [] });
  });

  it("passes a PAC URL and rejects an inline PAC script", async () => {
    browser({ mode: "pac_script", pacScript: { url: "https://proxy.test/proxy.pac" } });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toEqual({
      type: "pac",
      pac_url: "https://proxy.test/proxy.pac",
      bypass: [],
    });

    browser({ mode: "pac_script", pacScript: { data: "function FindProxyForURL() { return 'DIRECT'; }" } });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBe("unknown");

    browser({ mode: "pac_script", pacScript: { url: "https://user:secret@proxy.test/rules.pac" } });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBe("unknown");

    browser({ mode: "pac_script", pacScript: { url: "not a URL" } });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBe("unknown");
  });

  it.each([
    ["http", "http", "http://proxy.test:8080"],
    ["https", "https", "https://proxy.test:443"],
    ["socks4", "socks4", "socks4://proxy.test:1080"],
    ["socks5", "socks5", "socks5://proxy.test:1080"],
  ])("maps a fixed %s proxy server", async (scheme, type) => {
    browser({ mode: "fixed_servers", rules: { singleProxy: { host: "proxy.test", port: 8080, scheme } } });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toEqual({
      type,
      host: "proxy.test",
      port: 8080,
      bypass: [],
    });
  });

  it("chooses the matching fixed server and carries bypass entries", async () => {
    const api = browser({
      mode: "fixed_servers",
      rules: {
        proxyForHttp: { host: "http-proxy.test", port: 8080 },
        proxyForHttps: { host: "https-proxy.test", port: 8443, scheme: "https" },
        fallbackProxy: { host: "fallback.test", port: 9000 },
        bypassList: ["localhost", "*.internal.test"],
      },
    });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toEqual({
      type: "https",
      host: "https-proxy.test",
      port: 8443,
      bypass: ["localhost", "*.internal.test"],
    });
    await expect(proxyFor("http://files.test/file.zip")).resolves.toEqual({
      type: "http",
      host: "http-proxy.test",
      port: 8080,
      bypass: ["localhost", "*.internal.test"],
    });
    expect(api.get).toHaveBeenCalledTimes(2);
  });

  it("uses a fallback server and omits an unspecified port", async () => {
    browser({ mode: "fixed_servers", rules: { fallbackProxy: { host: "proxy.test" } } });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toEqual({
      type: "http",
      host: "proxy.test",
      bypass: [],
    });
    browser({ mode: "fixed_servers", rules: { fallbackProxy: { host: "proxy.test" } } });
    await expect(proxyFor("http://files.test/file.zip")).resolves.toEqual({
      type: "http",
      host: "proxy.test",
      bypass: [],
    });
  });

  it("returns unknown for hidden, unreadable, unsupported, or credentialed proxy settings", async () => {
    browser({ mode: "fixed_servers", rules: { singleProxy: { host: "proxy.test", port: 8080 } } }, { levelOfControl: "controlled_by_other_extensions" });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBe("unknown");

    browser({ mode: "fixed_servers", rules: { singleProxy: { host: "proxy.test", port: 8080 } } }, { error: true });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBe("unknown");

    browser({ mode: "auto_detect" });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBe("unknown");

    browser({ mode: "fixed_servers", rules: { singleProxy: { host: "proxy.test", username: "user", password: "secret" } } });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBe("unknown");

    browser({ mode: "fixed_servers", rules: { singleProxy: { host: "user:secret@proxy.test" } } });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBe("unknown");

    browser({ mode: "fixed_servers", rules: { singleProxy: { host: "proxy.test", credential: "stored-id" } } });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBe("unknown");
  });

  it("returns unknown when no proxy API or no usable server is available", async () => {
    vi.stubGlobal("chrome", undefined);
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBeUndefined();

    browser({ mode: "fixed_servers", rules: {} });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBeUndefined();

    browser({ mode: "fixed_servers" });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBe("unknown");

    browser({ mode: "fixed_servers", rules: { singleProxy: { host: "", port: 0 } } });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBe("unknown");

    browser({ mode: "fixed_servers", rules: { singleProxy: { host: "proxy.test", scheme: "quic" } } });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBe("unknown");

    browser({ mode: "pac_script", pacScript: {} });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBe("unknown");
  });

  it("returns unknown for invalid links or invalid fixed server shapes", async () => {
    browser({ mode: "system" });
    await expect(proxyFor("not a URL")).resolves.toBe("unknown");

    browser({ mode: "fixed_servers", rules: { singleProxy: { host: "proxy.test", port: 70000 } } });
    await expect(proxyFor("https://files.test/file.zip")).resolves.toBe("unknown");
  });
});
