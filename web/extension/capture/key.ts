function hex(bytes: Uint8Array): string {
  return [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** The key of one click: hex SHA-256 of `${method}\n${link}\n` and the body. The same click makes the same key. */
export async function captureKey(method: string, link: string, body: Uint8Array | null): Promise<string> {
  const head = new TextEncoder().encode(`${method}\n${link}\n`);
  const all = new Uint8Array(head.length + (body?.length ?? 0));
  all.set(head);
  all.set(body ?? [], head.length);
  return hex(new Uint8Array(await crypto.subtle.digest("SHA-256", all)));
}
