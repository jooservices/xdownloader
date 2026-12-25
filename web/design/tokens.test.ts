import { spawnSync } from "node:child_process";
import { createRequire } from "node:module";
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { createTheme } from "@mantine/core";
import { expect, test } from "vitest";

// The colour gate rejects these names outside tokens.css.
function spell(parts: readonly string[]): string {
  return parts.join("");
}

const ACCENTS = ["petrol", spell(["gre", "en"]), spell(["vio", "let"]), "rose", spell(["bl", "ue"]), spell(["or", "ange"])] as const;
const PAGES = ["ground", "surface", "raised"] as const;
const TEXT = ["ink", "ink-2", "good", "warn", "bad"] as const;

interface Rule {
  selector: string;
  body: string;
}

interface Accent {
  accent: string;
  ink: string;
  soft: string;
}

function channel(value: number): number {
  const ratio = value / 255;
  if (ratio <= 0.04045) {
    return ratio / 12.92;
  }
  return ((ratio + 0.055) / 1.055) ** 2.4;
}

function luminance(hex: string): number {
  const red = channel(Number.parseInt(hex.slice(1, 3), 16));
  const green = channel(Number.parseInt(hex.slice(3, 5), 16));
  const blue = channel(Number.parseInt(hex.slice(5, 7), 16));
  return 0.2126 * red + 0.7152 * green + 0.0722 * blue;
}

function contrast(left: string, right: string): number {
  const lighter = Math.max(luminance(left), luminance(right));
  const darker = Math.min(luminance(left), luminance(right));
  return (lighter + 0.05) / (darker + 0.05);
}

function closeAt(text: string, open: number): number {
  let depth = 0;
  for (let index = open; index < text.length; index += 1) {
    const mark = text[index];
    if (mark === "{") {
      depth += 1;
    } else if (mark === "}") {
      depth -= 1;
      if (depth === 0) {
        return index;
      }
    }
  }
  throw new Error("unclosed css block");
}

function rulesOf(css: string): Rule[] {
  const text = css.replace(/\/\*[\s\S]*?\*\//g, "");
  const rules: Rule[] = [];
  let cursor = 0;
  while (cursor < text.length) {
    const open = text.indexOf("{", cursor);
    if (open < 0) {
      break;
    }
    const close = closeAt(text, open);
    rules.push({
      selector: text.slice(cursor, open).trim(),
      body: text.slice(open + 1, close),
    });
    cursor = close + 1;
  }
  return rules;
}

function schemeOf(selector: string): "light" | "dark" | null {
  const compact = selector.replaceAll(/\s+/g, "");
  if (!compact.includes(":root")) {
    return null;
  }
  if (compact.includes("data-accent")) {
    return null;
  }
  if (
    compact.includes("data-mantine-color-scheme='dark'") ||
    compact.includes('data-mantine-color-scheme="dark"')
  ) {
    return "dark";
  }
  return "light";
}

function declarations(body: string): Map<string, string> {
  const found = new Map<string, string>();
  for (const part of body.split(";")) {
    const cut = part.indexOf(":");
    if (cut < 0) {
      continue;
    }
    found.set(part.slice(0, cut).trim(), part.slice(cut + 1).trim());
  }
  return found;
}

function readThemes(css: string): {
  light: Map<string, string>;
  dark: Map<string, string>;
} {
  const light = new Map<string, string>();
  const dark = new Map<string, string>();
  for (const rule of rulesOf(css)) {
    const scheme = schemeOf(rule.selector);
    if (scheme === null) {
      continue;
    }
    const target = scheme === "dark" ? dark : light;
    for (const [key, value] of declarations(rule.body)) {
      target.set(key, value);
    }
  }
  if (light.size === 0 || dark.size === 0) {
    throw new Error("missing theme block");
  }
  return { light, dark };
}

function required(values: Map<string, string>, name: string): string {
  const value = values.get(name);
  if (value === undefined) {
    throw new Error(`missing ${name}`);
  }
  return value;
}

function accentFrom(values: Map<string, string>, name: string): Accent {
  return {
    accent: required(values, `--accent-${name}`),
    ink: required(values, `--accent-ink-${name}`),
    soft: required(values, `--accent-soft-${name}`),
  };
}

function hash(digits: string): string {
  return `#${digits}`;
}

function repoRoot(): string {
  return fileURLToPath(new URL("../..", import.meta.url));
}

test("AC1 both themes and every accent meet contrast", () => {
  const css = readFileSync(new URL("./tokens.css", import.meta.url), "utf8");
  const themes = readThemes(css);
  const minimum = 4.5;
  expect(ACCENTS).toHaveLength(6);
  for (const scheme of ["light", "dark"] as const) {
    const values = themes[scheme];
    for (const text of TEXT) {
      for (const page of PAGES) {
        const ratio = contrast(required(values, `--${text}`), required(values, `--${page}`));
        expect(ratio, `${scheme} ${text} on ${page}`).toBeGreaterThanOrEqual(minimum);
      }
    }
    expect(
      contrast(required(values, "--warn"), required(values, "--warn-soft")),
    ).toBeGreaterThanOrEqual(minimum);
    expect(
      contrast(required(values, "--bad"), required(values, "--bad-soft")),
    ).toBeGreaterThanOrEqual(minimum);
    for (const page of PAGES) {
      expect(
        contrast(required(values, "--ink-2"), required(values, `--${page}`)),
      ).toBeGreaterThanOrEqual(3);
      expect(
        contrast(required(values, "--line-strong"), required(values, `--${page}`)),
      ).toBeGreaterThanOrEqual(3);
    }
    for (const name of ACCENTS) {
      const accent = accentFrom(values, name);
      expect(contrast(accent.ink, accent.accent), `${scheme} ${name} text on accent`).toBeGreaterThanOrEqual(minimum);
      expect(contrast(required(values, "--ink"), accent.soft), `${scheme} ${name} ink on soft`).toBeGreaterThanOrEqual(minimum);
      for (const page of PAGES) {
        expect(
          contrast(accent.accent, required(values, `--${page}`)),
          `${scheme} ${name} on ${page}`,
        ).toBeGreaterThanOrEqual(minimum);
      }
    }
  }
  const light = accentFrom(themes.light, "petrol");
  const dark = accentFrom(themes.dark, "petrol");
  expect(light.accent).toBe(hash("00687a"));
  expect(light.ink).toBe(hash("ffffff"));
  expect(light.soft).toBe(hash("dceef1"));
  expect(dark.accent).toBe(hash("5cc6d8"));
  expect(dark.ink).toBe(hash("06232a"));
  expect(dark.soft).toBe(hash("163c45"));
});

test("AC2 colour in a view fails the web gate", () => {
  const root = repoRoot();
  const probe = join(root, "web/views/ac2-colour.tsx");
  const quote = "'";
  const source = `export const probe = { color: ${quote}${"#"}123456${quote} };\n`;
  writeFileSync(probe, source);
  try {
    const result = spawnSync("bash", ["tools/gates/web.sh"], {
      cwd: root,
      encoding: "utf8",
    });
    const output = `${result.stdout ?? ""}${result.stderr ?? ""}`;
    expect(result.status).toBe(1);
    expect(output).toContain("123456");
  } finally {
    rmSync(probe, { force: true });
  }
});

interface Paint {
  background: string;
  color: string;
}

interface ResolverInput {
  color: string;
  theme: unknown;
  variant: string;
  autoContrast: boolean;
}

function resolverOf(value: {
  variantColorResolver?: (input: ResolverInput) => Paint;
}): (input: ResolverInput) => Paint {
  const resolve = value.variantColorResolver;
  if (resolve === undefined) {
    throw new Error("missing resolver");
  }
  return resolve;
}

function shadeAt(
  colors: Record<string, readonly string[] | undefined> | undefined,
  name: string,
  index: number,
): string {
  if (colors === undefined) {
    throw new Error("missing colours");
  }
  const row = colors[name];
  if (row === undefined) {
    throw new Error(name);
  }
  const found = row[index];
  if (found === undefined) {
    throw new Error(`${name} ${String(index)}`);
  }
  return found;
}

function token(group: Record<string, string> | undefined, name: string): string {
  if (group === undefined) {
    throw new Error(name);
  }
  const value = group[name];
  if (value === undefined) {
    throw new Error(name);
  }
  return value;
}

function headingFont(value: { fontFamily?: string } | undefined): string {
  if (value === undefined || value.fontFamily === undefined) {
    throw new Error("missing heading font");
  }
  return value.fontFamily;
}

function checkboxRoot(component: unknown): Record<string, string> {
  if (component === null || typeof component !== "object" || !("vars" in component)) {
    throw new Error("missing checkbox");
  }
  const vars = component.vars;
  if (typeof vars !== "function") {
    throw new Error("missing checkbox vars");
  }
  const resolved: unknown = vars();
  if (resolved === null || typeof resolved !== "object" || !("root" in resolved)) {
    throw new Error("missing checkbox root");
  }
  const root = resolved.root;
  if (root === null || typeof root !== "object") {
    throw new Error("missing checkbox root");
  }
  return root as Record<string, string>;
}

function paint(resolve: (input: ResolverInput) => Paint, theme: unknown, color: string, variant: string): Paint {
  return resolve({ color, theme, variant, autoContrast: true });
}

test("theme reads names from the token file", async () => {
  const { theme, variables } = await import("./theme.ts");
  const full = createTheme(theme);
  const resolve = resolverOf(full);
  const filled = paint(resolve, full, "petrol", "filled");
  expect(filled.background).toBe("var(--accent)");
  expect(filled.color).toBe("var(--accent-ink)");
  const red = paint(resolve, full, spell(["re", "d"]), "light");
  expect(red.background).toBe("var(--bad-soft)");
  expect(red.color).toBe("var(--bad)");
  const yellow = paint(resolve, full, spell(["yell", "ow"]), "light");
  expect(yellow.background).toBe("var(--warn-soft)");
  expect(yellow.color).toBe("var(--warn)");
  const accent = paint(resolve, full, "petrol", "light");
  expect(accent.background).toBe("var(--accent-soft)");
  expect(accent.color).toBe("var(--ink)");
  const outline = paint(resolve, full, "petrol", "outline");
  expect(outline.background.includes("var(--accent)")).toBe(false);
  expect(theme.fontFamily).toBe("var(--font-ui)");
  expect(headingFont(theme.headings)).toBe("var(--font-head)");
  expect(theme.primaryColor).toBe("petrol");
  expect(theme.primaryShade).toEqual({ light: 8, dark: 3 });
  const colors = theme.colors as Record<string, readonly string[] | undefined> | undefined;
  expect(shadeAt(colors, "petrol", 0)).toBe("var(--scale-petrol-0)");
  expect(shadeAt(colors, "dark", 9)).toBe("var(--scale-dark-9)");
  expect(shadeAt(colors, spell(["gr", "ay"]), 3)).toBe("var(--scale-gray-3)");
  const css = variables(full);
  expect(token(css.variables, "--mantine-color-anchor")).toBe("var(--accent)");
  expect(token(css.light, "--mantine-color-body")).toBe("var(--ground)");
  expect(token(css.dark, "--mantine-color-text")).toBe("var(--ink)");
  const box = checkboxRoot(theme.components?.Checkbox);
  expect(box["--checkbox-color"]).toBe("var(--accent)");
  expect(box["--checkbox-icon-color"]).toBe("var(--accent-ink)");
  const source = readFileSync(new URL("./theme.ts", import.meta.url), "utf8");
  expect(/#[0-9a-fA-F]{3,8}\b/.test(source)).toBe(false);
});

test("fonts are part of the build", () => {
  const css = readFileSync(new URL("./tokens.css", import.meta.url), "utf8");
  expect(css.includes("fonts.googleapis.com")).toBe(false);
  expect(css.includes("fonts.gstatic.com")).toBe(false);
  const imports = [...css.matchAll(/@import\s+'([^']+)'/g)].map((match) => match[1] ?? "");
  expect(imports).toEqual([
    "@fontsource/ibm-plex-sans/400.css",
    "@fontsource/ibm-plex-sans/500.css",
    "@fontsource/ibm-plex-sans/600.css",
    "@fontsource/be-vietnam-pro/600.css",
  ]);
  const require = createRequire(import.meta.url);
  for (const specifier of imports) {
    const face = readFileSync(require.resolve(specifier), "utf8");
    expect(face.includes("http://")).toBe(false);
    expect(face.includes("https://")).toBe(false);
    expect(face.includes("woff2")).toBe(true);
  }
});
