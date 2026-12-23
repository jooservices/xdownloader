import { main } from "./generate-lib.mjs";

process.exitCode = await main(process.argv.slice(2));
