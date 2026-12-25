import { useMantineColorScheme } from "@mantine/core";
import { usePreferences, type Preferences } from "@xdownloader/data";
import { LanguageProvider } from "@xdownloader/design/i18n";
import { useEffect, type JSX, type ReactNode } from "react";

const SCHEME: Record<Preferences["theme"], "light" | "dark" | "auto"> = { light: "light", dark: "dark", system: "auto" };

/** Puts the theme, accent, text size and language of the preferences on the page, as soon as they are known or changed. */
export function useAppearance(preferences: Preferences | undefined): void {
  const { setColorScheme } = useMantineColorScheme();
  useEffect(() => {
    if (preferences === undefined) {
      return;
    }
    const root = document.documentElement;
    setColorScheme(SCHEME[preferences.theme]);
    root.dataset.accent = preferences.accent;
    root.dataset.textSize = preferences.text_size;
    root.lang = preferences.language;
  }, [preferences, setColorScheme]);
}

/** The language of the preferences for every text below; Vietnamese until they are known. */
export function Appearance(p: { children?: ReactNode }): JSX.Element {
  const { preferences } = usePreferences();
  useAppearance(preferences);
  return <LanguageProvider language={preferences?.language ?? "vi"}>{p.children}</LanguageProvider>;
}
