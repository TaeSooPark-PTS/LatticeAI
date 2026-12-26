import { describe, expect, it } from "vitest";

import { localDay, localMinute, storedMs } from "./storedTime";

describe("stored times", () => {
  it("reads a stamp without a zone as UTC", () => {
    const at = Date.UTC(2026, 11, 24, 23, 30);
    for (const stamp of ["2026-12-24T23:30:00", "2026-12-24 23:30:00", "2026-12-24T23:30", "2026-12-24T23:30:00Z", "2026-12-25T08:30:00+09:00"]) {
      expect(storedMs(stamp)).toBe(at);
      expect(localDay(stamp)).toBe("2026-12-25");
      expect(localMinute(stamp)).toBe("2026-12-25 08:30");
    }
  });

  it("does not move a day without a time", () => {
    expect(localDay("2026-12-25")).toBe("2026-12-25");
    expect(localMinute("2026-12-25")).toBe("2026-12-25");
    expect(storedMs("2026-12-25")).toBe(Date.UTC(2026, 11, 24, 15));
  });

  it("shows what is not a time as it is", () => {
    expect(localDay("recently")).toBe("recently");
    expect(localMinute("9")).toBe("9");
    expect(localDay("2026-13-45T10:00")).toBe("2026-13-45T10:00");
    expect(localMinute(null)).toBe("");
    expect(localDay(undefined)).toBe("");
  });
});
