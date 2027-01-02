import { mkdir, writeFile } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "vite";

const here = dirname(fileURLToPath(import.meta.url));
const names = process.argv.slice(2);
// "preview" builds only the pages that tools open as plain pages (dist/preview); no name builds every browser and the preview.
const previewOnly = names.length === 1 && names[0] === "preview";
const targets = previewOnly ? [] : names.length > 0 ? names : ["chrome", "edge", "firefox"];

function manifest(browser) {
  return {
    manifest_version: 3,
    name: "xDownloader",
    version: "0.1.0",
    description: "Catch browser downloads with xDownloader",
    permissions: ["downloads", "nativeMessaging", "storage", "contextMenus", "scripting", "activeTab"],
    optional_permissions:
      browser === "firefox"
        ? ["cookies", "webRequest", "webRequestBlocking", "proxy", "clipboardRead", "tabs"]
        : ["cookies", "webRequest", "proxy", "clipboardRead", "tabs"],
    optional_host_permissions: ["<all_urls>"],
    content_scripts: [
      {
        matches: ["http://*/*", "https://*/*"],
        js: ["caught.js", "player-button.js"],
        run_at: "document_idle",
      },
    ],
    action: { default_title: "xDownloader", default_popup: "popup/index.html" },
    options_ui: { page: "options/index.html", open_in_tab: true },
    background:
      browser === "firefox"
        ? { scripts: ["background.js"], type: "module" }
        : { service_worker: "background.js", type: "module" },
    ...(browser === "firefox" ? { browser_specific_settings: { gecko: { id: "xdownloader@joos.vn" } } } : {}),
  };
}

for (const browser of targets) {
  if (!["chrome", "edge", "firefox"].includes(browser)) throw new Error(`Unknown browser ${browser}`);
  const outDir = resolve(here, "dist", `${browser}-mv3`);
  await build({
    root: resolve(here, "entrypoints"),
    base: "./",
    logLevel: "warn",
    configFile: false,
    define: { __BROWSER__: JSON.stringify(browser) },
    build: {
      outDir,
      emptyOutDir: true,
      target: "es2022",
      minify: false,
      rollupOptions: {
        input: {
          background: resolve(here, "entrypoints/background.ts"),
          "popup/index": resolve(here, "entrypoints/popup/index.html"),
          "options/index": resolve(here, "entrypoints/options/index.html"),
        },
        output: { entryFileNames: "[name].js", chunkFileNames: "chunks/[name]-[hash].js", assetFileNames: "assets/[name]-[hash][extname]" },
      },
    },
  });
  await buildBundle(outDir, resolve(here, "entrypoints/caught-boot.ts"), "caught.js", false);
  await buildBundle(outDir, resolve(here, "entrypoints/player-button-boot.ts"), "player-button.js", false);
  await mkdir(outDir, { recursive: true });
  await writeFile(resolve(outDir, "manifest.json"), `${JSON.stringify(manifest(browser), null, 2)}\n`);
}

const previewDir = resolve(here, "dist/preview");
await buildBundle(previewDir, resolve(here, "entrypoints/caught-preview.tsx"), "caught-preview.js", true);
await writeFile(resolve(previewDir, "index.html"), previewPage("V68", "caught-preview", false));
await buildBundle(previewDir, resolve(here, "entrypoints/popup-preview.tsx"), "popup-preview.js", false);
await writeFile(resolve(previewDir, "popup.html"), previewPage("V69", "popup-preview", true));
await buildBundle(previewDir, resolve(here, "entrypoints/popup-media-preview.tsx"), "popup-media-preview.js", false);
await writeFile(resolve(previewDir, "popup-media.html"), previewPage("V66", "popup-media-preview", true));
await buildBundle(previewDir, resolve(here, "entrypoints/popup-downloads-preview.tsx"), "popup-downloads-preview.js", false);
await writeFile(resolve(previewDir, "popup-downloads.html"), previewPage("V65", "popup-downloads-preview", true));
await buildBundle(previewDir, resolve(here, "entrypoints/player-button-preview.tsx"), "player-button-preview.js", false);
await writeFile(resolve(previewDir, "player-button.html"), previewPage("V67", "player-button-preview", true));

function previewPage(title, name, popup) {
  return `<!doctype html>
<html lang="vi">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <title>${title}</title>${popup ? `\n    <link rel="stylesheet" href="./${name}.css" />` : ""}
  </head>
  <body>${popup ? '\n    <div id="app"></div>' : ""}
    <script src="./${name}.js"></script>
  </body>
</html>
`;
}

async function buildBundle(outDir, input, fileName, emptyOutDir) {
  await build({
    root: resolve(here, "entrypoints"),
    base: "./",
    logLevel: "warn",
    configFile: false,
    publicDir: false,
    build: {
      outDir,
      emptyOutDir,
      target: "es2022",
      minify: false,
      cssCodeSplit: false,
      modulePreload: false,
      rollupOptions: {
        input,
        output: {
          format: "iife",
          inlineDynamicImports: true,
          entryFileNames: fileName,
          // The one stylesheet of a bundle is named after it, so that its page can link it.
          assetFileNames: (asset) => (asset.names.some((name) => name.endsWith(".css")) ? fileName.replace(/\.js$/, ".css") : "assets/[name]-[hash][extname]"),
        },
      },
    },
  });
}
