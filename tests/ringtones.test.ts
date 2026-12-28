import { existsSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { DEFAULT_RINGTONE, RINGTONES, ringtoneById } from "../src/lib/ringtones";

describe("ringtones", () => {
  it("ships every catalogued file in public/ringtones", () => {
    for (const tone of RINGTONES) {
      const path = join(process.cwd(), "public", tone.file.replace(/^\//, ""));
      expect(existsSync(path), `${tone.id} → ${tone.file}`).toBe(true);
    }
  });

  it("keeps ids unique and the default selectable", () => {
    const ids = RINGTONES.map((tone) => tone.id);
    expect(new Set(ids).size).toBe(ids.length);
    expect(ids).toContain(DEFAULT_RINGTONE);
  });

  it("falls back to the first tone for an unknown id", () => {
    expect(ringtoneById("nope").id).toBe(RINGTONES[0].id);
    expect(ringtoneById(undefined).id).toBe(RINGTONES[0].id);
    expect(ringtoneById("solarium").name).toBe("Solarium");
  });
});
