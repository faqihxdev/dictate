/** One dictionary line. A deleted entry is kept so the deletion reaches the other machines. */
export interface Entry {
  text: string;
  ts: number;
  deleted: boolean;
}

export const MAX_ENTRIES = 5_000;
const MAX_TEXT = 200;
/** A clock this far ahead would pin an entry against every later edit. */
const MAX_CLOCK_SKEW = 24 * 60 * 60_000;

export function parseEntries(body: unknown, now: number): Entry[] | null {
  if (typeof body !== "object" || body === null) return null;
  const list = (body as { entries?: unknown }).entries;
  if (!Array.isArray(list) || list.length > MAX_ENTRIES) return null;
  const entries: Entry[] = [];
  for (const item of list) {
    if (typeof item !== "object" || item === null) return null;
    const { text, ts, deleted } = item as Record<string, unknown>;
    if (typeof text !== "string" || typeof deleted !== "boolean" || typeof ts !== "number") return null;
    const clean = text.trim();
    if (!clean || clean !== text || clean.length > MAX_TEXT || /[\r\n]/.test(clean) || clean.startsWith("#")) return null;
    if (!Number.isSafeInteger(ts) || ts < 0 || ts > now + MAX_CLOCK_SKEW) return null;
    entries.push({ text, ts, deleted });
  }
  return entries;
}

/** Last writer wins per line; on a tie the line is kept, since losing a word is worse than keeping one. */
export function wins(incoming: Entry, current: Entry | undefined): boolean {
  if (!current) return true;
  if (incoming.ts !== current.ts) return incoming.ts > current.ts;
  return !incoming.deleted && current.deleted;
}
