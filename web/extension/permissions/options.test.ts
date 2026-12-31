import { describe, expect, it, vi } from "vitest";
import { permissionState, renderOptions, requestPermission, type PermissionApi } from "./options.ts";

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
