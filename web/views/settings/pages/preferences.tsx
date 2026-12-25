import { useConnection, usePreferences, type Preferences } from "@xdownloader/data";
import { useState } from "react";

export interface Pref<K extends keyof Preferences> {
  value: Preferences[K] | undefined;
  off: boolean;
  failed: string | null;
  save(next: Preferences[K]): void;
}

/** One field of the preferences: its value, a way to save it alone, and the code of the last refusal. Locked while the engine does not answer. */
export function usePref<K extends keyof Preferences>(field: K): Pref<K> {
  const { preferences, change } = usePreferences();
  const connected = useConnection().state === "open";
  const [failed, setFailed] = useState<string | null>(null);
  const save = (next: Preferences[K]): void => {
    void change({ [field]: next } as Partial<Preferences>).then((saved) => setFailed(saved.kind === "failed" ? saved.code : saved.kind === "conflict" ? "revision.old" : null));
  };
  return { value: preferences?.[field], off: !connected || preferences === undefined, failed, save };
}
