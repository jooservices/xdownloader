// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from "vitest";
import { runMenu, type MenuTools } from "../capture/menus.ts";
import {
  hasPermission,
  loadPermissionState,
  mountOptions,
  permissionState,
  removePermission,
  renderOptions,
  requestPermission,
  type PermissionApi,
  type PermissionDetails,
  type PermissionsApi,
} from "./options.ts";

afterEach(() => {
  document.body.innerHTML = "";
});

describe("AC2 options page explains optional browser support", () => {
  it("shows proxy as unavailable when the browser object has no proxy API", () => {
    expect(permissionState({})).toMatchObject({ proxy: false });
  });

  it("keeps proxy available when the browser object provides its API", () => {
    expect(permissionState({ proxy: {} })).toMatchObject({ proxy: true });
  });

  it("explains why proxy is unavailable", () => {
    expect(renderOptions({ proxy: false })).toContain("Đi theo proxy</strong><span>Không khả dụng trong trình duyệt này");
  });

  it("offers proxy permission when its API exists", () => {
    expect(renderOptions({ proxy: true })).toContain('data-permission="proxy"');
  });

  it("does not ask for a permission until the user requests it", async () => {
    const permissions: PermissionApi = { request: vi.fn(async () => true) };
    expect(permissions.request).not.toHaveBeenCalled();
    await requestPermission(permissions, "cookies");
    expect(permissions.request).toHaveBeenCalledWith({ permissions: ["cookies"] });
  });

  it("requests all-sites access as an optional host permission", async () => {
    const permissions: PermissionApi = { request: vi.fn(async () => true) };
    await requestPermission(permissions, "all-sites");
    expect(permissions.request).toHaveBeenCalledWith({ origins: ["<all_urls>"] });
  });

  it("requests response and host access together for Chrome and Edge", async () => {
    const permissions: PermissionApi = { request: vi.fn(async () => true) };
    await requestPermission(permissions, "inline-response", "chrome");
    await requestPermission(permissions, "inline-response", "edge");
    expect(permissions.request).toHaveBeenNthCalledWith(1, { permissions: ["webRequest"], origins: ["<all_urls>"] });
    expect(permissions.request).toHaveBeenNthCalledWith(2, { permissions: ["webRequest"], origins: ["<all_urls>"] });
  });

  it("also requests webRequestBlocking in Firefox", async () => {
    const permissions: PermissionApi = { request: vi.fn(async () => true) };
    await requestPermission(permissions, "inline-response", "firefox");
    expect(permissions.request).toHaveBeenCalledWith({
      permissions: ["webRequest", "webRequestBlocking"],
      origins: ["<all_urls>"],
    });
  });

  it("explains how inline media is offered", () => {
    const options = renderOptions({ proxy: false });
    expect(options).toContain('data-permission="inline-response"');
    expect(options).toContain("biểu mẫu");
  });

  it("returns the browser decision when optional access is declined", async () => {
    const permissions: PermissionApi = { request: vi.fn(async () => false) };
    await expect(requestPermission(permissions, "proxy")).resolves.toBe(false);
  });
});

function fakePermissions(initialTabs: boolean, grantResult = true, removeResult = true) {
  let hasTabs = initialTabs;
  const contains = vi.fn(async (details: PermissionDetails) =>
    "permissions" in details && details.permissions.includes("tabs") ? hasTabs : false,
  );
  const request = vi.fn(async (details: PermissionDetails) => {
    if ("permissions" in details && details.permissions.includes("tabs") && grantResult) hasTabs = true;
    return grantResult;
  });
  const remove = vi.fn(async (details: PermissionDetails) => {
    if ("permissions" in details && details.permissions.includes("tabs") && removeResult) hasTabs = false;
    return removeResult;
  });
  return { api: { contains, request, remove } satisfies PermissionsApi, contains, request, remove };
}

async function flushClicks(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
}

describe("XDWL-555 tabs permission row in options page", () => {
  it("AC1: Given permissions.contains true, when the page renders, then the tabs row shows granted", async () => {
    const root = document.createElement("div");
    const fake = fakePermissions(true);

    await mountOptions(root, {}, fake.api);

    expect(fake.contains).toHaveBeenCalledWith({ permissions: ["tabs"] });
    const row = root.querySelector('[data-permission-row="tabs"]');
    expect(row?.textContent).toContain("Tải link từ mọi tab");
    expect(root.querySelector('[data-permission-state="tabs"]')?.textContent).toBe("Đã cấp");
    expect(root.querySelector('[data-permission-remove="tabs"]')).not.toBeNull();
    expect(root.querySelector('[data-permission="tabs"]')).toBeNull();
  });

  it("AC1: Given permissions.contains false, when the page renders, then the tabs row shows not granted and offers grant", async () => {
    const root = document.createElement("div");
    const fake = fakePermissions(false);

    await mountOptions(root, {}, fake.api);

    expect(fake.contains).toHaveBeenCalledWith({ permissions: ["tabs"] });
    expect(root.querySelector('[data-permission-state="tabs"]')?.textContent).toBe("Chưa cấp");
    const grantButton = root.querySelector<HTMLButtonElement>('[data-permission="tabs"]');
    expect(grantButton).not.toBeNull();
    expect(root.querySelector('[data-permission-remove="tabs"]')).toBeNull();

    grantButton?.click();
    await flushClicks();

    expect(fake.request).toHaveBeenCalledWith({ permissions: ["tabs"] });
    expect(root.querySelector('[data-permission-state="tabs"]')?.textContent).toBe("Đã cấp");
    expect(root.querySelector('[data-permission-remove="tabs"]')).not.toBeNull();
  });

  it("AC2: Given Remove, when clicked, then permissions.remove is called with tabs and all-tabs asks again next time", async () => {
    const root = document.createElement("div");
    const fake = fakePermissions(true);

    await mountOptions(root, {}, fake.api);
    root.querySelector<HTMLButtonElement>('[data-permission-remove="tabs"]')?.click();
    await flushClicks();

    expect(fake.remove).toHaveBeenCalledWith({ permissions: ["tabs"] });
    expect(root.querySelector('[data-permission-state="tabs"]')?.textContent).toBe("Chưa cấp");
    expect(root.querySelector('[data-permission="tabs"]')).not.toBeNull();

    const menuTools: MenuTools = {
      has: (permission) => fake.api.contains({ permissions: [permission] }),
      request: (permission) => fake.api.request({ permissions: [permission] }),
      create: vi.fn(),
      tabs: vi.fn(async () => [{ id: 1, url: "https://example.test/file.zip", incognito: false }]),
      askPage: vi.fn(async () => ({})),
      tell: vi.fn(async () => undefined),
      call: vi.fn(async () => ({ id: "res-1" })) as MenuTools["call"],
      headers: vi.fn(async () => []),
      open: vi.fn(),
      engineOrigin: () => "http://127.0.0.1:17480",
    };

    await runMenu("tabs", {}, { id: 1, incognito: false }, menuTools);
    expect(fake.request).toHaveBeenCalledWith({ permissions: ["tabs"] });
  });

  it("keeps the tabs state unchanged when grant or remove is declined", async () => {
    const root = document.createElement("div");
    const declinedGrant = fakePermissions(false, false, true);
    await mountOptions(root, {}, declinedGrant.api, "firefox");
    root.querySelector<HTMLButtonElement>('[data-permission="tabs"]')?.click();
    await flushClicks();
    expect(root.querySelector('[data-permission-state="tabs"]')?.textContent).toBe("Chưa cấp");

    const declinedRemove = fakePermissions(true, true, false);
    await mountOptions(root, { proxy: {} }, declinedRemove.api, "edge");
    root.querySelector<HTMLButtonElement>('[data-permission-remove="tabs"]')?.click();
    await flushClicks();
    expect(root.querySelector('[data-permission-state="tabs"]')?.textContent).toBe("Đã cấp");
  });

  it("requests non-tabs permissions from mounted buttons without toggling tabs state", async () => {
    const root = document.createElement("div");
    const fake = fakePermissions(false);
    await mountOptions(root, { proxy: {} }, fake.api, "firefox");

    root.querySelector<HTMLButtonElement>('[data-permission="cookies"]')?.click();
    await flushClicks();

    expect(fake.request).toHaveBeenCalledWith({ permissions: ["cookies"] });
    expect(root.querySelector('[data-permission-state="tabs"]')?.textContent).toBe("Chưa cấp");
  });

  it("checks, requests and removes tabs via helper functions", async () => {
    const fake = fakePermissions(true);
    await expect(loadPermissionState({ proxy: {} }, fake.api)).resolves.toEqual({ proxy: true, tabs: true });
    await expect(hasPermission(fake.api, "tabs", "firefox")).resolves.toBe(true);
    await expect(removePermission(fake.api, "tabs")).resolves.toBe(true);
    await expect(hasPermission(fake.api, "tabs")).resolves.toBe(false);
    await expect(removePermission(fake.api, "inline-response", "firefox")).resolves.toBe(true);
    expect(fake.remove).toHaveBeenNthCalledWith(1, { permissions: ["tabs"] });
    expect(fake.remove).toHaveBeenNthCalledWith(2, {
      permissions: ["webRequest", "webRequestBlocking"],
      origins: ["<all_urls>"],
    });
  });

  it("does not add a second status role to keep proxy status unique", () => {
    const root = document.createElement("div");
    root.innerHTML = renderOptions({ proxy: false, tabs: true });
    expect(root.querySelectorAll('[role="status"]')).toHaveLength(1);
  });
});
