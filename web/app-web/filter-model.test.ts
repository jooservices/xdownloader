import { expect, test } from "vitest";
import { buildFilter, defaultFilterName, EMPTY_FILTER, parseFilter, toMbInput } from "../views/downloads/filter-model.ts";

test("parseFilter reads sites, tags, byte sizes in MB, added_within and boolean flags", () => {
  expect(parseFilter("site:media.xiph.org,site:blender.org,tag:3D,size_from:100000000,size_to:500000000,added_within:7d,missing:true,duplicate:true")).toEqual({
    ...EMPTY_FILTER,
    sites: ["media.xiph.org", "blender.org"],
    tags: ["3D"],
    sizeFromMb: 100,
    sizeToMb: 500,
    addedWithin: "7d",
    missing: true,
    duplicate: true,
  });
});

test("parseFilter ignores unknown, empty, duplicate or invalid clauses", () => {
  expect(parseFilter("")).toEqual(EMPTY_FILTER);
  expect(parseFilter("site:a.com,site:a.com,tag:x,tag:x,size_from:nope,size_to:-5,added_within:99d,missing:false,duplicate:false,unknown:1,bare")).toEqual({
    ...EMPTY_FILTER,
    sites: ["a.com"],
    tags: ["x"],
  });
});

test("buildFilter converts MB to bytes and omits tags when not allowed", () => {
  const form = {
    ...EMPTY_FILTER,
    sites: [" media.xiph.org ", ""],
    tags: ["Linux"],
    sizeFromMb: 100,
    sizeToMb: 250.5,
    addedWithin: "30d" as const,
    missing: true,
    duplicate: true,
  };
  expect(buildFilter(form, true)).toBe("site:media.xiph.org,tag:Linux,size_from:100000000,size_to:250500000,added_within:30d,missing:true,duplicate:true");
  expect(buildFilter(form, false)).toBe("site:media.xiph.org,size_from:100000000,size_to:250500000,added_within:30d,missing:true,duplicate:true");
  expect(buildFilter(EMPTY_FILTER, true)).toBe("");
});

test("defaultFilterName prefers typed name, then site, then tag, then filter text", () => {
  expect(defaultFilterName({ ...EMPTY_FILTER, pinName: "  Của tôi  ", sites: ["a.com"] }, "site:a.com")).toBe("Của tôi");
  expect(defaultFilterName({ ...EMPTY_FILTER, sites: ["a.com"] }, "site:a.com")).toBe("a.com");
  expect(defaultFilterName({ ...EMPTY_FILTER, tags: ["3D"] }, "tag:3D")).toBe("3D");
  expect(defaultFilterName(EMPTY_FILTER, "missing:true")).toBe("missing:true");
});

test("toMbInput handles numbers, numeric strings and empty or invalid values", () => {
  expect(toMbInput(100)).toBe(100);
  expect(toMbInput("25")).toBe(25);
  expect(toMbInput("")).toBe("");
  expect(toMbInput("   ")).toBe("");
  expect(toMbInput(-1)).toBe("");
  expect(toMbInput("abc")).toBe("");
});
