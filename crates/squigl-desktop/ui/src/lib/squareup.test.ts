import { describe, expect, it } from "vitest";
import type { Quad } from "./engine";
import { startCorners, statusText, usable, withCorner } from "./squareup";

describe("squaring up", () => {
  it("says where it is in plain words", () => {
    expect(statusText({ kind: "off" }, null)).toBe("");
    expect(statusText({ kind: "editing" }, null)).toContain("Put the four corners");
    expect(statusText({ kind: "editing" }, null, true)).toContain("a guess");
    expect(statusText({ kind: "calibrating", samples: 0, needed: 20 }, null)).toBe("Looking at the picture…");
    expect(statusText({ kind: "calibrating", samples: 7, needed: 20 }, null)).toBe(
      "Looking at the picture… 7 of 20",
    );
    const locked = { kind: "locked", roll: 8, shear: 2, keystone: [0.1, 0], confidence: 0.97 } as const;
    expect(statusText({ ...locked, keystone: [0.1, 0], applied: "full" }, null)).toBe("Squared up.");
    expect(statusText({ ...locked, keystone: [0.1, 0], applied: "nothing" }, null)).toContain("Already square");
    expect(statusText({ ...locked, keystone: [0.1, 0], applied: "unsure" }, null)).toContain("corners by hand");
    expect(
      statusText(
        { kind: "needs-model" },
        { name: "page geometry", kind: "geometry", phase: { phase: "not-installed", size: 136_864_450 } },
      ),
    ).toBe("Working the angle out needs a model. Not downloaded yet (137 MB)");
  });

  it("starts the corners inside the picture and keeps a moved one there", () => {
    const start = startCorners([1000, 500]);
    expect(start).toEqual([
      [100, 50],
      [900, 50],
      [900, 450],
      [100, 450],
    ]);
    expect(withCorner(start, 1, [1200, -30], [1000, 500])[1]).toEqual([1000, 0]);
    // The others stay, and the original is not touched.
    expect(withCorner(start, 1, [700, 80], [1000, 500])[0]).toEqual([100, 50]);
    expect(start[1]).toEqual([900, 50]);
  });

  it("takes only corners that go once round a shape without dents", () => {
    const square: Quad = [
      [10, 10],
      [200, 20],
      [210, 180],
      [5, 170],
    ];
    expect(usable(square)).toBe(true);
    // Two corners swapped: the outline crosses itself.
    expect(usable([square[0], square[2], square[1], square[3]])).toBe(false);
    // The wrong way round.
    expect(usable([square[3], square[2], square[1], square[0]])).toBe(false);
    // A dent.
    expect(usable([square[0], square[1], [60, 60], square[3]])).toBe(false);
    // Three in a line.
    expect(
      usable([
        [0, 0],
        [100, 0],
        [200, 0],
        [0, 100],
      ]),
    ).toBe(false);
  });
});
