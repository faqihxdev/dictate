import { describe, expect, it } from "vitest";
import { parseEntries, wins } from "../src/merge.ts";

const now = 1_800_000_000_000;

describe("parseEntries", () => {
  it("accepts terms and replacements", () => {
    const entries = [
      { text: "Growatt", ts: now, deleted: false },
      { text: "btw -> by the way", ts: now - 5, deleted: true },
    ];
    expect(parseEntries({ entries }, now)).toEqual(entries);
  });

  it("rejects malformed lines", () => {
    for (const text of ["", " padded", "two\nlines", "# comment", "x".repeat(201)]) {
      expect(parseEntries({ entries: [{ text, ts: now, deleted: false }] }, now)).toBeNull();
    }
    expect(parseEntries({ entries: [{ text: "a", ts: "1", deleted: false }] }, now)).toBeNull();
    expect(parseEntries({ entries: "a" }, now)).toBeNull();
    expect(parseEntries(null, now)).toBeNull();
  });

  it("rejects timestamps far in the future", () => {
    expect(parseEntries({ entries: [{ text: "a", ts: now + 2 * 86_400_000, deleted: false }] }, now)).toBeNull();
  });
});

describe("wins", () => {
  const kept = { text: "a", ts: 10, deleted: false };
  const gone = { text: "a", ts: 10, deleted: true };

  it("prefers the newer edit", () => {
    expect(wins({ ...gone, ts: 11 }, kept)).toBe(true);
    expect(wins({ ...kept, ts: 9 }, gone)).toBe(false);
    expect(wins(kept, undefined)).toBe(true);
  });

  it("keeps the line on a tie", () => {
    expect(wins(kept, gone)).toBe(true);
    expect(wins(gone, kept)).toBe(false);
    expect(wins(kept, kept)).toBe(false);
  });
});
