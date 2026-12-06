// The squared-up view: what the engine's rectify slice says, in words, and the
// arithmetic of setting the corners by hand (view pixels of the raw picture,
// clockwise from the top-left).
import type { Quad } from "./engine";
import { describe, type ModelStatus } from "./reading";

export type Applied = "full" | "quarter-turn" | "nothing" | "unsure";

export type RectifyState =
  | { kind: "off" }
  | { kind: "unavailable" }
  | { kind: "needs-model" }
  | { kind: "calibrating"; samples: number; needed: number }
  | {
      kind: "locked";
      applied: Applied;
      roll: number;
      shear: number;
      keystone: [number, number];
      confidence: number;
    }
  | { kind: "corners" }
  | { kind: "editing" }
  | { kind: "failed"; error: string };

export interface RectifySlice {
  enabled: boolean;
  gate: boolean;
  state: RectifyState;
  /** The corners set by hand, on the raw picture's view. */
  corners: Quad | null;
  /** While they are being set: the engine's guess at them, when it has one. */
  suggested: Quad | null;
}

/** Where squaring up is, for the bar under the toolbar. */
export function statusText(state: RectifyState, model: ModelStatus | null, guessed = false): string {
  switch (state.kind) {
    case "off":
      return "";
    case "unavailable":
      return "This build cannot work the angle out by itself. Set the corners by hand.";
    case "needs-model":
      return model
        ? `Working the angle out needs a model. ${describe(model.phase)}`
        : "Working the angle out needs a model.";
    case "calibrating":
      return state.samples === 0
        ? "Looking at the picture…"
        : `Looking at the picture… ${Math.min(state.samples, state.needed)} of ${state.needed}`;
    case "locked":
      switch (state.applied) {
        case "full":
          return "Squared up.";
        case "quarter-turn":
          return "Turned the right way up.";
        case "nothing":
          return "Already square: left as it is.";
        case "unsure":
          return "Could not tell which way up this is: left as it is. Set the corners by hand, or look again.";
      }
    // eslint-disable-next-line no-fallthrough
    case "corners":
      return "Squared up by the corners you set.";
    case "editing":
      return guessed
        ? "These corners are a guess. Move any that are off, then use them."
        : "Put the four corners on the page or screen, then use them.";
    case "failed":
      return `Could not square up: ${state.error}`;
  }
}

/** Where the handles start: the picture's corners, a tenth of the way in. */
export function startCorners([vw, vh]: [number, number]): Quad {
  const [dx, dy] = [vw * 0.1, vh * 0.1];
  return [
    [dx, dy],
    [vw - dx, dy],
    [vw - dx, vh - dy],
    [dx, vh - dy],
  ];
}

/** `corners` with corner `i` at `to`, kept inside the view. */
export function withCorner(corners: Quad, i: number, to: [number, number], [vw, vh]: [number, number]): Quad {
  const next = corners.map((c) => [...c]) as Quad;
  next[i] = [Math.min(Math.max(to[0], 0), vw), Math.min(Math.max(to[1], 0), vh)];
  return next;
}

/**
 * Whether the corners, in order, go once round a shape with no dents and no
 * crossing: the only kind that can be squared up.
 */
export function usable(corners: Quad): boolean {
  let sign = 0;
  for (let i = 0; i < 4; i++) {
    const [a, b, c] = [corners[i]!, corners[(i + 1) % 4]!, corners[(i + 2) % 4]!];
    const cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
    // Clockwise on a screen (y down) is a positive turn at every corner.
    if (Math.abs(cross) < 16) return false;
    if (sign === 0) sign = Math.sign(cross);
    else if (Math.sign(cross) !== sign) return false;
  }
  return sign > 0;
}

export const CORNER_NAMES = ["Top-left", "Top-right", "Bottom-right", "Bottom-left"] as const;
