import { defineConfig } from "wxt";

export default defineConfig({
  manifestVersion: 3,
  outDir: "dist",
  zip: { artifactTemplate: "{{browser}}.zip" },
  manifest: {
    name: "xDownloader",
    description: "Catch browser downloads with xDownloader",
    permissions: ["downloads", "nativeMessaging", "storage", "contextMenus", "scripting", "activeTab"],
    optional_permissions: ["cookies", "webRequest", "proxy", "clipboardRead"],
    optional_host_permissions: ["<all_urls>"],
    action: { default_title: "xDownloader" },
  },
});
