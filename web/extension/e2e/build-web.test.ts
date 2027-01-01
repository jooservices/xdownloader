import { mkdirSync, mkdtempSync, rmSync, writeFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { buildWeb } from "./build-web.ts";

// XDWL-558 AC1: a fresh checkout has no web/app-web/dist; buildWeb builds it through the workspace root, where web/ has no package.json.

let root = "";

/** A small repository: the root owns the workspace, web/ owns nothing, app-web builds a dist/index.html. */
function layout(build: string): string {
  const app = join(root, "web/app-web");
  mkdirSync(app, { recursive: true });
  writeFileSync(join(root, "package.json"), JSON.stringify({ name: "fixture", private: true, workspaces: ["web/app-web"] }));
  writeFileSync(join(app, "package.json"), JSON.stringify({ name: "@xdownloader/app-web", version: "0.0.0", private: true, scripts: { build: "node build.mjs" } }));
  writeFileSync(join(app, "build.mjs"), build);
  return join(app, "dist");
}

const BUILD = `import { mkdirSync, writeFileSync } from "node:fs";
mkdirSync("dist", { recursive: true });
writeFileSync("dist/index.html", "<!doctype html>");
`;

beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), "xd-build-web-"));
});

afterEach(() => {
  rmSync(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
});

// Owner rule: no time limit on a test (0 turns the limit off); each case starts a real npm.
describe("buildWeb", { timeout: 0 }, () => {
  it("AC1: builds dist through the workspace root when dist is missing", () => {
    const dist = layout(BUILD);
    expect(existsSync(dist)).toBe(false);
    buildWeb(root, dist);
    expect(existsSync(join(dist, "index.html"))).toBe(true);
  });

  it("does not build again when dist already has index.html", () => {
    const dist = layout('throw new Error("must not run");');
    mkdirSync(dist, { recursive: true });
    writeFileSync(join(dist, "index.html"), "built");
    expect(() => {
      buildWeb(root, dist);
    }).not.toThrow();
  });

  it("throws when the build fails", () => {
    const dist = layout("process.exit(3);");
    expect(() => {
      buildWeb(root, dist);
    }).toThrow("npm run build -w @xdownloader/app-web failed");
  });
});
