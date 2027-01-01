/// <reference types="node" />
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";

/**
 * The engine serves the built Web UI and refuses to start without it. The npm workspaces are declared by the package.json of the
 * repository root (web/ has none), so the build runs there with -w, the same way CI builds it.
 */
export function buildWeb(root: string, dist: string): void {
  if (existsSync(join(dist, "index.html"))) return;
  const done = spawnSync("npm", ["run", "build", "-w", "@xdownloader/app-web"], { cwd: root, stdio: "inherit", shell: process.platform === "win32" });
  if (done.status !== 0) throw new Error("npm run build -w @xdownloader/app-web failed");
}
