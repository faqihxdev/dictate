import { DurableObject } from "cloudflare:workers";
import { MAX_ENTRIES, parseEntries, wins, type Entry } from "./merge.ts";

export interface Env {
  DICTIONARY: DurableObjectNamespace<Dictionary>;
  TOKEN_HASH: string;
}

const MAX_BODY = 1_000_000;

export class Dictionary extends DurableObject<Env> {
  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    ctx.storage.sql.exec("CREATE TABLE IF NOT EXISTS entries (text TEXT PRIMARY KEY, ts INTEGER NOT NULL, deleted INTEGER NOT NULL)");
  }

  /** Merges a machine's entries and returns the merged dictionary. */
  sync(incoming: Entry[]): Entry[] {
    const sql = this.ctx.storage.sql;
    const current = new Map<string, Entry>();
    for (const row of sql.exec<{ text: string; ts: number; deleted: number }>("SELECT text, ts, deleted FROM entries")) {
      current.set(row.text, { text: row.text, ts: row.ts, deleted: row.deleted === 1 });
    }
    for (const entry of incoming) {
      if (!wins(entry, current.get(entry.text))) continue;
      if (!current.has(entry.text) && current.size >= MAX_ENTRIES) continue;
      current.set(entry.text, entry);
      sql.exec(
        "INSERT INTO entries (text, ts, deleted) VALUES (?, ?, ?) ON CONFLICT(text) DO UPDATE SET ts = excluded.ts, deleted = excluded.deleted",
        entry.text,
        entry.ts,
        entry.deleted ? 1 : 0,
      );
    }
    return [...current.values()];
  }
}

export default {
  async fetch(request, env): Promise<Response> {
    const { pathname } = new URL(request.url);
    if (pathname !== "/v1/sync") return new Response(null, { status: 404 });
    if (request.method !== "POST") return new Response(null, { status: 405 });
    if (!(await bearerMatches(request, env.TOKEN_HASH))) return new Response(null, { status: 401 });

    const body = await request.text();
    if (body.length > MAX_BODY) return new Response(null, { status: 413 });
    let parsed: unknown;
    try {
      parsed = JSON.parse(body);
    } catch {
      return new Response(null, { status: 400 });
    }
    const entries = parseEntries(parsed, Date.now());
    if (!entries) return new Response(null, { status: 400 });

    const merged = await env.DICTIONARY.getByName("default").sync(entries);
    return Response.json({ entries: merged }, { headers: { "cache-control": "no-store" } });
  },
} satisfies ExportedHandler<Env>;

/** Equal-time comparison of the bearer token against a stored SHA-256 hex digest. */
async function bearerMatches(request: Request, hash: string | undefined): Promise<boolean> {
  const match = /^Bearer\s+(\S{32,200})$/.exec(request.headers.get("authorization") ?? "");
  if (!match || !hash) return false;
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(match[1])));
  const expected = new Uint8Array(hash.match(/../g)?.map((h) => parseInt(h, 16)) ?? []);
  return expected.length === digest.length && crypto.subtle.timingSafeEqual(digest, expected);
}
