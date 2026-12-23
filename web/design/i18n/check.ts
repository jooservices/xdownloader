export function missingKeys(
  source: Readonly<Record<string, string>>,
  target: Readonly<Record<string, string>>,
): string[] {
  return Object.keys(source).filter((key) => !(key in target));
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
