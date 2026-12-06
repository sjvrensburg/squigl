import { describe, expect, it } from "vitest";
import { PROBLEMS } from "./engine";
import { guidance } from "./guidance";

describe("guidance", () => {
  it("has a title and steps for every problem the engine reports", () => {
    for (const p of PROBLEMS) {
      for (const platform of ["linux", "windows", "mac"] as const) {
        const g = guidance(p, platform);
        expect(g.title.length, p).toBeGreaterThan(0);
        expect(g.steps.length, p).toBeGreaterThan(0);
      }
    }
  });

  it("says what each system needs for the phone on USB", () => {
    expect(guidance("usb-switch", "windows").steps.join(" ")).toContain("USB debugging");
    expect(guidance("usb-switch", "linux").steps.join(" ")).not.toContain("USB debugging");
    expect(guidance("usb-access", "linux").steps[0]).toContain("70-squigl.rules");
    expect(guidance("usb-access", "windows").steps[0]).toContain("installer");
    expect(guidance("app-silent", "linux").steps[0]).toContain("Always open");
  });
});
