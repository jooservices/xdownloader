const PLURAL_FORM = /\.(zero|one|two|few|many|other)$/;

// A plural form `list.files.one` stands for the key `list.files`.
export function baseKey(key: string): string {
  return key.replace(PLURAL_FORM, "");
}

export function missingKeys(
  source: Readonly<Record<string, string>>,
  target: Readonly<Record<string, string>>,
): string[] {
  const have = new Set(Object.keys(target).map(baseKey));
  return Object.keys(source).filter((key) => !have.has(baseKey(key)));
}

export function checkKeys(
  vi: Readonly<Record<string, string>>,
  en: Readonly<Record<string, string>>,
  print: (line: string) => void,
): number {
  const lost = [
    ...missingKeys(vi, en).map((key) => `i18n: key ${key} is missing in en.json`),
    ...missingKeys(en, vi).map((key) => `i18n: key ${key} is missing in vi.json`),
  ];
  lost.forEach(print);
  return lost.length === 0 ? 0 : 1;
}
