import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { checkKeys } from "./check.ts";

const dir = process.argv[2] ?? dirname(fileURLToPath(import.meta.url));

function read(name: string): Record<string, string> {
  return JSON.parse(readFileSync(join(dir, name), "utf8")) as Record<string, string>;
}

process.exitCode = checkKeys(read("vi.json"), read("en.json"), console.log);
