import { type Key, type Language, type Values } from "@xdownloader/design/i18n";

const UNITS = ["B", "KB", "MB", "GB", "TB"];
const STEP = 1000;
const MINUTE = 60;
const HOUR = 3600;
const LOCALES: Record<Language, string> = { vi: "vi-VN", en: "en-US" };

type Say = (key: Key, values?: Values) => string;

/** 1 KB = 1000 bytes, as the disk makers count. One decimal at most, none when it would be zero: 5,9 GB, 642 MB. */
export function sizeText(n: number, lang: Language): string {
  let unit = 0;
  let value = n;
  while (value >= STEP && unit < UNITS.length - 1) {
    value /= STEP;
    unit += 1;
  }
  const number = new Intl.NumberFormat(LOCALES[lang], { maximumFractionDigits: unit === 0 ? 0 : 1 }).format(value);
  return `${number} ${UNITS[unit]}`;
}

/** Time left in words, the biggest unit first: 56 giây, 3 phút 5 giây, 2 giờ 4 phút. */
export function durationText(seconds: number, say: Say): string {
  if (seconds < MINUTE) {
    return say("time.seconds", { n: seconds });
  }
  if (seconds < HOUR) {
    const rest = seconds % MINUTE;
    const minutes = say("time.minutes", { n: Math.floor(seconds / MINUTE) });
    return rest === 0 ? minutes : `${minutes} ${say("time.seconds", { n: rest })}`;
  }
  const minutes = Math.floor((seconds % HOUR) / MINUTE);
  const hours = say("time.hours", { n: Math.floor(seconds / HOUR) });
  return minutes === 0 ? hours : `${hours} ${say("time.minutes", { n: minutes })}`;
}

