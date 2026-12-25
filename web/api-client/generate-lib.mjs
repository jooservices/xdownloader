import { readFile, writeFile } from "node:fs/promises";
import { fileURLToPath, pathToFileURL } from "node:url";
import openapiTS, { astToString } from "openapi-typescript";

const HERE = fileURLToPath(new URL(".", import.meta.url));
export const SPEC = new URL("../../api/openapi.yaml", pathToFileURL(HERE + "/"));
export const SCHEMA = new URL("schema.ts", pathToFileURL(HERE + "/"));
export const SCHEMA_NAME = "web/api-client/schema.ts";

export async function render(spec) {
  const ast = await openapiTS(spec, { enumValues: true });
  return astToString(ast).replaceAll("\r\n", "\n");
}

async function current(target) {
  return readFile(target, "utf8").then(
    (text) => text.replaceAll("\r\n", "\n"),
    () => null,
  );
}

export async function main(args, spec = SPEC, target = SCHEMA, out = console) {
  const text = await render(spec);
  if (args.includes("--check")) {
    if ((await current(target)) === text) {
      return 0;
    }
    out.error(`${SCHEMA_NAME} is out of date: run node web/api-client/generate.mjs`);
    return 1;
  }
  await writeFile(target, text);
  return 0;
}
