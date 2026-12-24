import { expect, it } from "vitest";
import { translate } from "@xdownloader/design/i18n";
import en from "../design/i18n/en.json" with { type: "json" };
import vi from "../design/i18n/vi.json" with { type: "json" };
import { durationText, sizeText } from "./format.ts";

const say = (key: keyof typeof vi, values?: Record<string, string | number>) => translate(vi, key, values);

it.each([
  [0, "0 B"],
  [999, "999 B"],
  [21_000_000, "21 MB"],
  [12_400_000, "12,4 MB"],
  [266_300_000, "266,3 MB"],
  [642_000_000, "642 MB"],
  [5_900_000_000, "5,9 GB"],
  [81_000_000_000, "81 GB"],
  [2_500_000_000_000, "2,5 TB"],
  [4_000_000_000_000_000, "4.000 TB"],
])("%i bytes in Vietnamese is %s", (n, text) => {
  expect(sizeText(n, "vi")).toBe(text);
});

it("English writes the decimal point", () => {
  expect(sizeText(5_900_000_000, "en")).toBe("5.9 GB");
});

it.each([
  [0, "0 giây"],
  [56, "56 giây"],
  [60, "1 phút"],
  [185, "3 phút 5 giây"],
  [3600, "1 giờ"],
  [7440, "2 giờ 4 phút"],
])("%i seconds is %s", (seconds, text) => {
  expect(durationText(seconds, say)).toBe(text);
});

it("the words of time exist in English too", () => {
  expect(en["time.seconds"]).toContain("{n}");
});
