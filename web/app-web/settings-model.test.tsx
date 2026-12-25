import { renderHook } from "@testing-library/react";
import { useText } from "@xdownloader/design/i18n";
import { expect, test } from "vitest";
import { pages } from "../views/settings/pages.tsx";
import { fold, pageOf, search, type Say } from "../views/settings/search-model.ts";

const say: Say = renderHook(() => useText()).result.current;
const names = (query: string) => search(pages, query, say).map((hit) => say(hit.row?.label ?? hit.page.title));

test("fold drops accents, đ and case", () => {
  expect(fold("Kết nối ĐANG Đổi")).toBe("ket noi dang doi");
});

test("a word without accents finds the rows with their page", () => {
  const hits = search(pages, "ket noi", say);
  expect(hits.map((hit) => [say(hit.row?.label ?? hit.page.title), say(hit.page.title)])).toEqual([
    ["Kết nối mỗi file", "Tải và kết nối"],
    ["Đổi kết nối chậm", "Tải và kết nối"],
    ["Kết nối giống trình duyệt", "Tải và kết nối"],
  ]);
});

test("the hint of a row is searched too", () => {
  expect(names("server")).toContain("Kết nối mỗi file");
});

test("a page with no matching row is found by its title or its words", () => {
  expect(search(pages, "chung va", say).some((hit) => hit.row === null && hit.page.id === "general")).toBe(true);
  expect(search(pages, "nguoi dung", say).map((hit) => hit.page.id)).toEqual(["users"]);
  expect(search(pages, "mac dinh", say).some((hit) => hit.row === null && hit.page.id === "downloads")).toBe(true);
});

test("nothing matches a word that is nowhere", () => {
  expect(search(pages, "zzzz", say)).toEqual([]);
});

test("pageOf opens the named page, else the first", () => {
  expect(pageOf(pages, "proxy").id).toBe("proxy");
  expect(pageOf(pages, "nope").id).toBe(pages[0]?.id);
  expect(pageOf(pages, undefined).id).toBe(pages[0]?.id);
});

test("every row has a unique id and every page a unique id", () => {
  const rows = pages.flatMap((page) => page.groups.flatMap((group) => group.rows.map((row) => row.id)));
  expect(new Set(rows).size).toBe(rows.length);
  expect(new Set(pages.map((page) => page.id)).size).toBe(pages.length);
});
