import { describe, expect, it } from "vitest";
import {
  colourIndexForKey,
  formatBytes,
  formatDuration,
  formatOffset,
  formatOffsetSpoken,
  formatShortcut,
  initialsOf,
  participantsLine,
  relativeDay,
  secondsUntil,
  sectionLabelFor,
  snapshotsLine,
  speakerLabel,
  statusLine,
  titleOf,
} from "./format";

describe("formatOffset", () => {
  it("pads minutes and seconds under an hour", () => {
    expect(formatOffset(0)).toBe("00:00");
    expect(formatOffset(130_000)).toBe("02:10");
    expect(formatOffset(59 * 60_000 + 59_999)).toBe("59:59");
  });
  it("switches to h:mm:ss past an hour", () => {
    expect(formatOffset(3_725_000)).toBe("1:02:05");
    expect(formatOffset(36_000_000)).toBe("10:00:00");
  });
  it("clamps negative offsets to zero", () => {
    expect(formatOffset(-5000)).toBe("00:00");
  });
});

describe("formatDuration", () => {
  it("covers each range", () => {
    expect(formatDuration(20_000)).toBe("under a minute");
    expect(formatDuration(2_880_000)).toBe("48 min");
    expect(formatDuration(3_600_000)).toBe("1 h");
    expect(formatDuration(5_400_000)).toBe("1 h 30 min");
  });
  it("rounds 59.5 minutes up to a whole hour", () => {
    expect(formatDuration(59.5 * 60_000)).toBe("1 h");
  });
});

describe("formatOffsetSpoken", () => {
  it("pluralises each unit", () => {
    expect(formatOffsetSpoken(0)).toBe("0 seconds");
    expect(formatOffsetSpoken(61_000)).toBe("1 minute 1 second");
    expect(formatOffsetSpoken(12 * 60_000 + 41_000)).toBe("12 minutes 41 seconds");
    expect(formatOffsetSpoken(3_600_000)).toBe("1 hour 0 seconds");
  });
});

describe("formatBytes", () => {
  it("uses decimal units", () => {
    expect(formatBytes(512_000)).toBe("512 KB");
    expect(formatBytes(48_400_000)).toBe("48 MB");
    expect(formatBytes(31_200_000_000)).toBe("31.2 GB");
    expect(formatBytes(250_000_000_000)).toBe("250 GB");
  });
});

describe("sectionLabelFor / relativeDay", () => {
  const now = new Date("2026-11-20T15:00:00Z"); // a Friday
  it("labels by distance in whole days", () => {
    expect(sectionLabelFor("2026-11-20T09:00:00Z", now)).toBe("Today");
    expect(sectionLabelFor("2026-11-19T23:30:00Z", now)).toBe("Yesterday");
    expect(sectionLabelFor("2026-11-17T10:00:00Z", now)).toBe("Tuesday");
    expect(sectionLabelFor("2026-11-10T10:00:00Z", now)).toBe("Last week");
    expect(sectionLabelFor("2026-10-01T10:00:00Z", now)).toBe("October 2026");
  });
  it("treats a clock that is slightly ahead as today", () => {
    expect(sectionLabelFor("2026-11-21T01:00:00Z", now)).toBe("Today");
  });
  it("shows the time today, and never the vague 'Last week' in the menu", () => {
    expect(relativeDay("2026-11-20T09:05:00Z", now)).toMatch(/9:05/);
    expect(relativeDay("2026-11-19T09:05:00Z", now)).toBe("Yesterday");
    expect(relativeDay("2026-11-10T10:00:00Z", now)).toMatch(/10/);
    expect(relativeDay("2026-11-10T10:00:00Z", now)).not.toBe("Last week");
  });
});

describe("participantsLine", () => {
  it("keeps Me last and counts the overflow", () => {
    expect(participantsLine(["Me", "Priya", "Daniel"])).toBe("Priya, Daniel, Me");
    expect(participantsLine(["Priya", "Me", "Daniel", "Asha", "Tom"])).toBe("Priya, Daniel, Me, +2");
    expect(participantsLine(["A", "B", "C", "D"])).toBe("A, B, C, +1");
    expect(participantsLine([])).toBe("");
  });
});

describe("small labels", () => {
  it("falls back to a title by app", () => {
    expect(titleOf({ title: "Weekly sync", app: "teams" })).toBe("Weekly sync");
    expect(titleOf({ title: "   ", app: "teams" })).toBe("Teams call");
    expect(titleOf({ title: null, app: "manual" })).toBe("Recording");
  });
  it("counts snapshots and meetings", () => {
    expect(snapshotsLine(0)).toBe("");
    expect(snapshotsLine(1)).toBe("1 snapshot");
    expect(snapshotsLine(6)).toBe("6 snapshots");
    expect(statusLine(1, 2_000_000)).toBe("1 meeting · 2 MB");
    expect(statusLine(142, 31_200_000_000)).toBe("142 meetings · 31.2 GB");
  });
  it("counts down to an instant and stops at zero", () => {
    const now = Date.parse("2026-11-20T15:00:00Z");
    expect(secondsUntil("2026-11-20T15:00:09.200Z", now)).toBe(10);
    expect(secondsUntil("2026-11-20T14:59:00Z", now)).toBe(0);
  });
  it("names unnamed speakers by colour", () => {
    expect(speakerLabel("Priya", 3)).toBe("Priya");
    expect(speakerLabel(null, 3)).toBe("Speaker 4");
  });
  it("makes initials", () => {
    expect(initialsOf("Priya")).toBe("Pr");
    expect(initialsOf("  Daniel   Ortiz ")).toBe("DO");
    expect(initialsOf("Ana Maria de Souza")).toBe("AS");
    expect(initialsOf("")).toBe("");
  });
});

describe("colourIndexForKey", () => {
  it("reserves 0 for the microphone", () => {
    expect(colourIndexForKey("mic")).toBe(0);
    expect(colourIndexForKey("mic", [0, 1, 2])).toBe(0);
  });
  it("follows the key's number when free", () => {
    expect(colourIndexForKey("spk_3")).toBe(3);
    expect(colourIndexForKey("spk_11")).toBe(3);
  });
  it("never hands a remote speaker index 0", () => {
    expect(colourIndexForKey("spk_0")).toBe(1);
    expect(colourIndexForKey("spk_8")).toBe(1);
    expect(colourIndexForKey("someone")).toBe(1);
  });
  it("takes the first free index when the preferred one is used", () => {
    expect(colourIndexForKey("spk_3", [3])).toBe(1);
    expect(colourIndexForKey("spk_3", [1, 2, 3])).toBe(4);
  });
  it("still returns 1 to 7 when every colour is taken", () => {
    const all = [1, 2, 3, 4, 5, 6, 7];
    for (const key of ["spk_3", "spk_0", "x"]) {
      const idx = colourIndexForKey(key, all);
      expect(idx).toBeGreaterThanOrEqual(1);
      expect(idx).toBeLessThanOrEqual(7);
    }
  });
});

describe("formatShortcut", () => {
  it("turns an accelerator into glyphs", () => {
    expect(formatShortcut("Control+Alt+Super+R")).toBe("⌃⌥⌘R");
    expect(formatShortcut("Cmd+Shift+Space")).toBe("⌘⇧␣");
    expect(formatShortcut("Command+ArrowLeft")).toBe("⌘←");
  });
  it("passes glyph strings through", () => {
    expect(formatShortcut("⌃⌥⌘R")).toBe("⌃⌥⌘R");
  });
});
