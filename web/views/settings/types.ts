import type { Key } from "@xdownloader/design/i18n";
import type { ReactNode } from "react";

export interface SettingsRow {
  id: string;
  label: Key;
  hint?: Key;
  control: ReactNode;
}

export interface SettingsPage {
  id: string;
  title: Key;
  words: Key[];
  groups: { title: Key; rows: SettingsRow[] }[];
}
