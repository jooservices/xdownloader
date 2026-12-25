import { defineConfig } from "vite";

// `npm run dev -- --sample` starts the app with sample data.
export function isSample(argv: readonly string[]): boolean {
  return argv.includes("--sample");
}

// The worker of the shell must keep the fixed name /sw.js; every other file is named with its hash.
export function entryName(chunk: { name: string }): string {
  return chunk.name === "sw" ? "sw.js" : "assets/[name]-[hash].js";
}

export default defineConfig({
  define: { __SAMPLE__: JSON.stringify(isSample(process.argv)) },
  // The preload polyfill is a script that the strict CSP (default-src 'self') may refuse; the browsers of the engine need none.
  build: { outDir: "dist", emptyOutDir: true, modulePreload: { polyfill: false }, rollupOptions: { input: { index: "index.html", sw: "sw.ts" }, output: { entryFileNames: entryName } } },
  // The events worker is a module file of its own, served from the engine (CSP default-src 'self' forbids data: workers).
  worker: { format: "es" },
});
