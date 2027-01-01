import { describeError } from "@xdownloader/design/errors";
import { useText, type Values } from "@xdownloader/design/i18n";

/** The sentence of the error catalogue for a code: its title and its text with the values filled in. */
export function useWords(): (code: string, values: Values) => { title: string; text: string } {
  const t = useText();
  return (code, values) => {
    const found = describeError(code, values);
    return { title: t(found.entry.title, found.values), text: t(found.entry.text, found.values) };
  };
}
