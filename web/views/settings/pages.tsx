import { PAGE_DEFS, type PageDef } from "./catalogue-data.ts";
import { Control } from "./Control.tsx";
import { v48 } from "./pages/v48.tsx";
import { v49 } from "./pages/v49.tsx";
import { v50 } from "./pages/v50.tsx";
import type { SettingsPage } from "./types.ts";

function toPage(def: PageDef): SettingsPage {
  return {
    id: def.id,
    title: def.title,
    words: def.words,
    groups: def.groups.map((group, g) => ({
      title: group.title,
      rows: group.rows.map(([label, hint, spec], r) => ({
        id: `${def.id}-${g}-${r}`,
        label,
        ...(hint !== null && { hint }),
        control: <Control name={label} spec={spec} />,
      })),
    })),
  };
}

/** Every settings page, in the order of the list. Users and Activity are pages of their own tickets: here only their names. */
export const pages: SettingsPage[] = [
  v48,
  v49,
  v50,
  ...PAGE_DEFS.map(toPage),
  { id: "users", title: "settings.users.title", words: [], groups: [] },
  { id: "activity", title: "settings.activity.title", words: [], groups: [] },
];
