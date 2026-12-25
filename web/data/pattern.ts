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

// The rules of names::legal for every system. The Windows names and the length limit stay with the engine.
function legal(name: string): string {
  let text = name.normalize("NFC").replace(/[/\\\p{Cc}]/gu, "_");
  if (text.startsWith("..")) text = text.replace(/^\.+/, "");
  return text.replace(/(?<![. ])[. ]+$/, "") || "download";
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
