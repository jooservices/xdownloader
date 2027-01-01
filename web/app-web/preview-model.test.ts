import { expect, test } from "vitest";
import type { FileEntry } from "@xdownloader/data";
import { download } from "../data/testkit.ts";
import { archiveFiles, archiveRows, fileSize, mediaType, previewFile, selectedCount, selectedSize } from "../views/detail/preview-model.ts";

const files: FileEntry[] = [
  { path: "Trips/Day 1/a.jpg", size: 1_200_000, selected: true, done: 0, encrypted: false },
  { path: "Trips/Day 1/b.MOV", size: 2_000_000, selected: false, done: 0, encrypted: false },
  { path: "Trips/readme.txt", size: 800_000, selected: false, done: 0, encrypted: false },
  { path: "Trips/Day 1", size: 3_200_000, selected: false, done: 0, encrypted: false },
];

test("media types cover explicit kinds and supported or unsupported extensions", () => {
  expect(mediaType("no extension")).toBe("unsupported");
  expect(mediaType("anything.bin", "video")).toBe("video");
  expect(mediaType("anything.bin", "audio")).toBe("audio");
  expect(mediaType("movie.MP4")).toBe("video");
  expect(mediaType("sound.flac")).toBe("audio");
  expect(mediaType("photo.svg")).toBe("image");
});

test("archive files omit directory entries and rows infer nested folder selection", () => {
  expect(archiveFiles(files)).toEqual(files.slice(0, 3));
  const selected = new Set(["Trips/Day 1/a.jpg"]);
  const rows = archiveRows(files, selected);
  expect(rows.map(({ kind, path, depth, selected: checked, indeterminate }) => ({ kind, path, depth, checked, indeterminate }))).toEqual([
    { kind: "folder", path: "Trips", depth: 0, checked: false, indeterminate: true },
    { kind: "folder", path: "Trips/Day 1", depth: 1, checked: false, indeterminate: true },
    { kind: "file", path: "Trips/Day 1/a.jpg", depth: 2, checked: true, indeterminate: false },
    { kind: "file", path: "Trips/Day 1/b.MOV", depth: 2, checked: false, indeterminate: false },
    { kind: "file", path: "Trips/readme.txt", depth: 1, checked: false, indeterminate: false },
  ]);
  expect(rows[1]?.size).toBe(3_200_000);
  expect(rows[0]?.size).toBe(4_000_000);
  expect(fileSize(3_100_000_000, "vi")).toBe("3,1 GB");
  expect(fileSize(1_400_000_000, "en")).toBe("1.4 GB");
  expect(fileSize(30_800_000, "vi")).toBe("30,8 MB");
  expect(archiveRows(files, new Set(files.slice(0, 3).map((file) => file.path))).filter((row) => row.kind === "folder").every((row) => row.selected && !row.indeterminate)).toBe(true);
  expect(archiveRows([], new Set())).toEqual([]);
});

test("archive preview prefers video or audio, falls back to image, then unsupported", () => {
  const archive = download("zip", 1, { name: "backup.zip", kind: "archive" });
  expect(previewFile(archive, files)).toEqual({ name: "b.MOV", path: "Trips/Day 1/b.MOV", type: "video" });
  expect(previewFile(archive, [{ ...files[0]!, path: "Trips/sound.flac" }])).toEqual({ name: "sound.flac", path: "Trips/sound.flac", type: "audio" });
  expect(previewFile(archive, [files[0]!])).toEqual({ name: "a.jpg", path: "Trips/Day 1/a.jpg", type: "image" });
  expect(previewFile(archive, [files[2]!])).toEqual({ name: "", type: "unsupported" });
  expect(previewFile(download("mp3", 1, { name: "song.flac", kind: "document" }), [])).toEqual({ name: "song.flac", type: "audio" });
  expect(previewFile(undefined, [])).toEqual({ name: "", type: "unsupported" });
});

test("selection count and totals handle exact and fractional MB in both locales", () => {
  const selected = new Set([files[0]!.path]);
  expect(selectedCount(files, selected)).toBe(1);
  expect(selectedSize(files, selected, "vi")).toBe("1,2 MB");
  expect(selectedSize(files, new Set(files.slice(0, 3).map((file) => file.path)), "en")).toBe("4 MB");
  expect(selectedSize([{ ...files[0]!, size: 1_400_000_000 }], new Set([files[0]!.path]), "vi")).toBe("1,4 GB");
  expect(selectedSize(files, new Set(), "vi")).toBe("0 MB");
});
