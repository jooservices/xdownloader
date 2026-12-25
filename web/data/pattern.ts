// The same folders as engine/features/library/src/domain/pattern.rs; api/pattern-cases.json holds them together.

export interface Words {
  kind: string;
  year: string;
  month: string;
  site: string;
  name: string;
}

export type Expanded = { path: string } | { unknownWord: string } | { outside: true };

const WORDS = new Map<string, keyof Words>(
  Object.entries({
    kind: ["type", "loai", "loại"],
    year: ["year", "nam", "năm"],
    month: ["month", "thang", "tháng"],
    site: ["site", "trang"],
    name: ["name", "ten", "tên"],
  }).flatMap(([key, names]) => names.map((name): [string, keyof Words] => [name, key as keyof Words])),
);

const LONGEST = 255;
const UNFINISHED = ".dang-tai";
const ENCODER = new TextEncoder();

function byteLength(text: string): number {
  return ENCODER.encode(text).length;
}

const ROOM = LONGEST - byteLength(UNFINISHED);

function trimEnd(name: string): string {
  return name.replace(/(?<![. ])[. ]+$/, "");
}

function orDownload(name: string): string {
  return name || "download";
}

function shortened(name: string): string {
  if (byteLength(name) <= ROOM) return name;
  const dot = name.lastIndexOf(".");
  const hasEnding = dot > 0 && byteLength(name.slice(dot)) <= ROOM / 2;
  const stem = hasEnding ? name.slice(0, dot) : name;
  const ending = hasEnding ? name.slice(dot) : "";
  let left = ROOM - byteLength(ending);
  let cut = "";
  for (const ch of stem) {
    const width = byteLength(ch);
    if (width > left) break;
    cut += ch;
    left -= width;
  }
  return `${orDownload(trimEnd(cut))}${ending}`;
}

// The rules of names::legal for macOS and Linux; Windows-only name rules stay with the engine.
function legal(name: string): string {
  let text = name.normalize("NFC").replace(/[/\\\p{Cc}]/gu, "_");
  if (text.startsWith("..")) text = text.replace(/^\.+/, "");
  return shortened(orDownload(trimEnd(text)));
}

export function expand(pattern: string, words: Words): Expanded {
  if (/^[/\\]/.test(pattern)) return { outside: true };
  const parts: string[] = [];
  for (const part of pattern.split("/").filter(Boolean)) {
    let unknown: string | undefined;
    const text = part.replace(/\{([^{}]*)\}/g, (whole, word: string) => {
      const key = WORDS.get(word);
      if (key) return words[key];
      unknown ??= word;
      return whole;
    });
    if (unknown !== undefined) return { unknownWord: unknown };
    parts.push(legal(text));
  }
  return { path: parts.join("/") };
}
