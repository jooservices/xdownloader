import { describe, expect, it } from "vitest";
import cases from "../../api/pattern-cases.json?raw";
import { expand, type Words } from "./pattern.ts";

interface Case {
  name: string;
  pattern: string;
  words: Words;
}

describe("expand", () => {
  it.each(JSON.parse(cases) as Case[])("$name", ({ name, pattern, words, ...expected }) => {
    expect(expand(pattern, words), name).toEqual(expected);
  });
});
