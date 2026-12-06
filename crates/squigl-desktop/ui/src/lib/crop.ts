// The selection as a read will see it, as the `selection_image` command sends it:
// a u32 (little-endian) header length, the JSON header, then RGBA.
import { invoke } from "@tauri-apps/api/core";
import type { Crop } from "./engine";

export interface CropHeader {
  width: number;
  height: number;
  /** Every `step`-th pixel was taken. */
  step: number;
  /** The selection's rectangle, in view pixels. */
  rect: Crop;
  /** The selection is a quad, squared up. */
  rectified: boolean;
}

export interface CropImage {
  header: CropHeader;
  rgba: Uint8ClampedArray;
}

/** The reply as a picture; null when it is empty (nothing selected) or not whole. */
export function parse(buffer: ArrayBuffer): CropImage | null {
  if (buffer.byteLength < 4) return null;
  const length = new DataView(buffer).getUint32(0, true);
  if (4 + length > buffer.byteLength) return null;
  let header: CropHeader;
  try {
    header = JSON.parse(new TextDecoder().decode(new Uint8Array(buffer, 4, length)));
  } catch {
    return null;
  }
  const size = header.width * header.height * 4;
  if (size === 0 || 4 + length + size !== buffer.byteLength) return null;
  return { header, rgba: new Uint8ClampedArray(buffer, 4 + length, size) };
}

export async function fetchCrop(): Promise<CropImage | null> {
  return parse(await invoke<ArrayBuffer>("selection_image"));
}

/** What the picture is, for the line under it and for assistive technology. */
export function describe({ width, height, step, rectified }: CropHeader): string {
  const parts = [`${width} by ${height} pixels`];
  if (rectified) parts.push("squared up");
  if (step > 1) parts.push(`every ${ordinal(step)} pixel`);
  return parts.join(", ");
}

const ordinal = (n: number) => (n === 2 ? "second" : n === 3 ? "third" : `${n}th`);

/** One wheel notch (or press of a button) resizes the box by this factor. */
export const RESIZE = 1.1;

/** The white point stays above the black point: the sliders' shared boundary. */
export const POINT_SPLIT = 50;
