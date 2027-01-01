import { expect, test } from "vitest";
import { initiallySelected, matchesName, previewUrl, visibleFiles, type FileChoice } from "../views/add/pick-files-model.ts";

const files: FileChoice[] = [
  { name: "blender-5.0.1-windows-x64.msi", kind: "file", fits: true, checksum: false },
  { name: "blender-5.0.1-windows-x64.zip", kind: "file", fits: false, checksum: false },
  { name: "blender-5.0.1-macos-arm64.dmg", kind: "file", fits: false, checksum: false },
  { name: "blender-5.0.1-linux-x64.tar.xz", kind: "file", fits: false, checksum: false },
  { name: "blender-5.0.1.sha256", kind: "file", fits: false, checksum: true },
  { name: "cover.webp", kind: "image", fits: false, checksum: false },
];

test("plain text is a case-insensitive substring and glob metacharacters stay literal", () => {
  expect(matchesName("Blender-Windows.zip", "windows")).toBe(true);
  expect(matchesName("a+b.zip", "+b")).toBe(true);
  expect(matchesName("a+b.zip", "a.b")).toBe(false);
  expect(matchesName("a+b.zip", "a+?.zip")).toBe(true);
  expect(matchesName("blender.zip", "   ")).toBe(true);
});

test("* and ? use case-insensitive whole-name glob matching", () => {
  expect(matchesName("blender-5.0.1-windows-x64.zip", "*.zip")).toBe(true);
  expect(matchesName("blender-5.0.1-windows-x64.zip", "blender-?.zip")).toBe(false);
  expect(matchesName("a7.zip", "a?.zip")).toBe(true);
  expect(matchesName("a77.zip", "a?.zip")).toBe(false);
  expect(matchesName("folder/a7.zip", "a?.zip")).toBe(false);
});

test("kind and name filters combine, and a blank filter shows all kinds", () => {
  expect(visibleFiles(files, "*.zip", "all").map((index) => files[index]?.name)).toEqual(["blender-5.0.1-windows-x64.zip"]);
  expect(visibleFiles(files, "blender", "image")).toEqual([]);
  expect(visibleFiles(files, "", "all")).toEqual([0, 1, 2, 3, 4, 5]);
});

test("the best fit and checksum start selected; otherwise all files start selected", () => {
  expect(initiallySelected(files).map((index) => files[index]?.name)).toEqual([
    "blender-5.0.1-windows-x64.msi",
    "blender-5.0.1.sha256",
  ]);
  const noFit = files.map((item) => ({ ...item, fits: false }));
  expect(initiallySelected(noFit)).toEqual([0, 1, 2, 3, 4, 5]);
});

test("previewUrl builds the same-origin preview route for a resolution entry", () => {
  expect(previewUrl("res_1", 0)).toBe("/api/v1/resolutions/res_1/entries/0/preview");
  expect(previewUrl("res/a b", 14)).toBe("/api/v1/resolutions/res%2Fa%20b/entries/14/preview");
});
