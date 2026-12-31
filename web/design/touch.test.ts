import { readFileSync } from "node:fs";
import { expect, test } from "vitest";

const css = readFileSync(new URL("./kit.css", import.meta.url), "utf8");

/** The body of the block of kit.css that applies on phone sizes and coarse pointers. */
function phoneBlock(): string {
  const start = css.indexOf("@media (max-width: 760px), (pointer: coarse) {");
  expect(start).toBeGreaterThan(-1);
  return css.slice(start, css.indexOf("\n}", start));
}

test("a NumberInput has a touch area of 44 px on phone sizes", () => {
  const block = phoneBlock();
  expect(block).toMatch(/\.mantine-NumberInput-input \{ min-height: 44px; \}/);
  expect(block).toMatch(/\.mantine-NumberInput-control \{ min-width: 44px; \}/);
});
