import { useConnection, usePreferences, type Preferences } from "@xdownloader/data";
import { createContext, useContext, useState, type JSX, type ReactNode } from "react";

type Shared = ReturnType<typeof usePreferences>;

const Context = createContext<Shared | null>(null);

/** One read of the preferences for every control of the page, so a change shows in all of them. */
export function PreferencesProvider(p: { children: ReactNode }): JSX.Element {
  return <Context value={usePreferences()}>{p.children}</Context>;
}

export interface Pref<K extends keyof Preferences> {
  value: Preferences[K] | undefined;
  off: boolean;
  failed: string | null;
  save(next: Preferences[K]): void;
}

/** One field of the preferences: its value, a way to save it alone, and the code of the last refusal. Locked while the engine does not answer. */
export function usePref<K extends keyof Preferences>(field: K): Pref<K> {
  const shared = useContext(Context);
  const connected = useConnection().state === "open";
  const [failed, setFailed] = useState<string | null>(null);
  const preferences = shared?.preferences;
  const save = (next: Preferences[K]): void => {
    void shared?.change({ [field]: next } as Partial<Preferences>).then((saved) => setFailed(saved.kind === "failed" ? saved.code : saved.kind === "conflict" ? "revision.old" : null));
  };
  return { value: preferences?.[field], off: !connected || preferences === undefined, failed, save };
}
