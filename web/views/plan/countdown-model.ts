import type { Key } from "@xdownloader/design/i18n";

export type Phase = "waiting" | "counting" | "cancelled" | "now";

export const COUNT_SECONDS = 60;

const MS = 1000;
const ACTIONS: Record<string, Key> = {
  shut_down: "countdown.shut_down",
  sleep: "countdown.sleep",
  hibernate: "countdown.hibernate",
  quit: "countdown.quit",
};

/** When the countdown ends: the time in the address (ms), or sixty seconds from now. */
export function untilOf(text: string | null, now: number): number {
  const asked = Number(text);
  return text !== null && text !== "" && Number.isFinite(asked) && asked > 0 ? asked : now + COUNT_SECONDS * MS;
}

/** The address of V29 for a countdown that ends at `until` (ms). */
export function countdownAddress(until: number): string {
  return `/schedule/countdown?until=${until}`;
}

/** Whole seconds left, counted up, from zero to sixty. */
export function secondsLeft(until: number, now: number): number {
  return Math.min(COUNT_SECONDS, Math.max(0, Math.ceil((until - now) / MS)));
}

/** The words for what the computer will do; nothing for "nothing" or a value that is not known. */
export function actionKey(when: string | undefined): Key | undefined {
  return when === undefined ? undefined : ACTIONS[when];
}

export function phaseOf(p: { ready: boolean; when: string | undefined; seconds: number; pressed: boolean }): Phase {
  if (!p.ready) {
    return "waiting";
  }
  if (actionKey(p.when) === undefined) {
    return "cancelled";
  }
  return p.pressed || p.seconds === 0 ? "now" : "counting";
}
