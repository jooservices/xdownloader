import { mkdir, writeFile } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "vite";

const here = dirname(fileURLToPath(import.meta.url));
const names = process.argv.slice(2);
const targets = names.length > 0 ? names : ["chrome", "edge", "firefox"];

function manifest(browser) {
  return {
    manifest_version: 3,
    name: "xDownloader",
    version: "0.1.0",
    description: "Catch browser downloads with xDownloader",
    permissions: ["downloads", "nativeMessaging", "storage", "contextMenus", "scripting", "activeTab"],
    optional_permissions:
      browser === "firefox"
        ? ["cookies", "webRequest", "webRequestBlocking", "proxy", "clipboardRead"]
        : ["cookies", "webRequest", "proxy", "clipboardRead"],
    optional_host_permissions: ["<all_urls>"],
    content_scripts: [
      {
        matches: ["http://*/*", "https://*/*"],
        js: ["caught.js"],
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
  await mkdir(outDir, { recursive: true });
  await writeFile(resolve(outDir, "manifest.json"), `${JSON.stringify(manifest(browser), null, 2)}\n`);
}

const previewDir = resolve(here, "dist/preview");
await buildBundle(previewDir, resolve(here, "entrypoints/caught-preview.tsx"), "caught-preview.js", true);
await writeFile(
  resolve(previewDir, "index.html"),
  `<!doctype html>
<html lang="vi">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <title>V68</title>
  </head>
  <body>
    <script src="./caught-preview.js"></script>
  </body>
</html>
`,
);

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
          assetFileNames: "assets/[name]-[hash][extname]",
        },
      },
    },
  });
}
