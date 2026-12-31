import type { JSX } from "react";
import { useCapabilities, usePreferences } from "@xdownloader/data";
import { useText } from "@xdownloader/design/i18n";
import { CommandPalette } from "../views/palette/CommandPalette.tsx";
import { placesFor } from "./frame-model.ts";
import { pages } from "./pages.ts";

export const PALETTE = "/downloads/palette";

/** V02 with the places this user may see: hidden by mode, capability or role, they are hidden here too. */
export function PaletteRoute(): JSX.Element {
  const t = useText();
  const capabilities = useCapabilities();
  const { preferences } = usePreferences();
  return <CommandPalette places={placesFor(pages, capabilities, preferences?.mode ?? "simple", t)} />;
}
