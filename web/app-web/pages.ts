import type { Key } from "@xdownloader/design/i18n";

export type Role = "admin" | "member" | "viewer";

export type PageEntry = {
  id: string;
  path: string;
  title: Key;
  advanced: boolean;
  capability?: string;
  role?: Role;
};

// One list of pages. Each entry becomes one route (see routes.tsx).
export const pages: PageEntry[] = [
  { id: "settings", path: "/settings", title: "settings.title", advanced: false },
  { id: "queues", path: "/queues", title: "queues.title", advanced: false },
  { id: "categories", path: "/categories", title: "categories.title", advanced: false },
  { id: "browse", path: "/browse", title: "browse.title", advanced: false },
];
