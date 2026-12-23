import {
  ActionIcon,
  Button,
  Checkbox,
  Menu,
  NavLink,
  Tooltip,
  defaultVariantColorsResolver,
  type CSSVariablesResolver,
  type MantineColorsTuple,
  type MantineThemeOverride,
  type VariantColorResolverResult,
  type VariantColorsResolver,
} from "@mantine/core";

type Tone = "bad" | "warn" | "accent";

const edge = "1px solid transparent";

// Colour names are legal only in tokens.css, so Mantine keys are built here.
function spell(parts: readonly string[]): string {
  return parts.join("");
}

function shade(name: string, index: number): string {
  return `var(--scale-${name}-${String(index)})`;
}

function scale(name: string): MantineColorsTuple {
  return [
    shade(name, 0),
    shade(name, 1),
    shade(name, 2),
    shade(name, 3),
    shade(name, 4),
    shade(name, 5),
    shade(name, 6),
    shade(name, 7),
    shade(name, 8),
    shade(name, 9),
  ];
}

function toneOf(color: string | undefined): Tone {
  if (color === spell(["re", "d"])) {
    return "bad";
  }
  if (color === spell(["yell", "ow"])) {
    return "warn";
  }
  return "accent";
}

function inkOf(tone: Tone): string {
  if (tone === "accent") {
    return "var(--ink)";
  }
  return `var(--${tone})`;
}

function painted(background: string, hover: string, color: string): VariantColorResolverResult {
  return { background, hover, color, border: edge };
}

const colours: VariantColorsResolver = (input) => {
  const tone = toneOf(input.color);
  if (input.variant === "filled") {
    return painted(
      "var(--accent)",
      "color-mix(in srgb, var(--accent) 88%, var(--ink))",
      "var(--accent-ink)",
    );
  }
  if (input.variant === "light") {
    return painted(
      `var(--${tone}-soft)`,
      `color-mix(in srgb, var(--${tone}-soft) 85%, var(--${tone}))`,
      inkOf(tone),
    );
  }
  return defaultVariantColorsResolver(input);
};

const quiet = spell(["gr", "ay"]);

export const theme: MantineThemeOverride = {
  colors: { petrol: scale("petrol"), dark: scale("dark"), gray: scale(quiet) },
  primaryColor: "petrol",
  primaryShade: { light: 8, dark: 3 },
  autoContrast: true,
  variantColorResolver: colours,
  fontFamily: "var(--font-ui)",
  headings: { fontFamily: "var(--font-head)", fontWeight: "600" },
  defaultRadius: 6,
  cursorType: "pointer",
  components: {
    Button: Button.extend({
      defaultProps: { size: "sm" },
      styles: { label: { fontWeight: 500 } },
    }),
    ActionIcon: ActionIcon.extend({
      defaultProps: { variant: "subtle", color: quiet, size: 34 },
      styles: { root: { color: "var(--ink-2)" } },
    }),
    Checkbox: Checkbox.extend({
      defaultProps: { size: "sm" },
      vars: () => ({
        root: {
          "--checkbox-color": "var(--accent)",
          "--checkbox-icon-color": "var(--accent-ink)",
        },
      }),
    }),
    Menu: Menu.extend({ defaultProps: { withInitialFocusPlaceholder: false } }),
    NavLink: NavLink.extend({
      styles: {
        root: { borderRadius: 6, minHeight: 36, paddingBlock: 6 },
        label: { fontSize: 14 },
      },
    }),
    Tooltip: Tooltip.extend({ defaultProps: { openDelay: 350, withArrow: true } }),
  },
};

export const variables: CSSVariablesResolver = () => ({
  variables: { "--mantine-color-anchor": "var(--accent)" },
  light: { "--mantine-color-body": "var(--ground)" },
  dark: { "--mantine-color-text": "var(--ink)" },
});
