import { defineConfig } from "vite";

// `npm run dev -- --sample` starts the app with sample data.
export function isSample(argv: readonly string[]): boolean {
  return argv.includes("--sample");
}

export default defineConfig({
  define: { __SAMPLE__: JSON.stringify(isSample(process.argv)) },
  build: { outDir: "dist", emptyOutDir: true },
  // The events worker is a module file of its own, served from the engine (CSP default-src 'self' forbids data: workers).
  worker: { format: "es" },
});
