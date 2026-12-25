// The engine reads If-Match only as a quoted revision (`If-Match: "4"`). A bare number is missing.
// An ETag taken from the engine's ETag header is already quoted, so it is sent on unchanged.
// An empty string means that header was absent; quoting it would invent a value.

const QUOTED = /^".*"$/;

/** The If-Match value for a revision the client read. `4` becomes `"4"`. */
export function ifMatch(revision: number | string): string {
  const text = String(revision);
  if (text.length === 0 || QUOTED.test(text)) {
    return text;
  }
  return `"${text}"`;
}
