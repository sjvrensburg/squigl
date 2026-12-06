import { expect, test } from "vitest";
import { describe, parse, type CropHeader } from "./crop";

function reply(header: CropHeader, pixels: number[]): ArrayBuffer {
  const json = new TextEncoder().encode(JSON.stringify(header));
  const bytes = new Uint8Array(4 + json.length + pixels.length);
  new DataView(bytes.buffer).setUint32(0, json.length, true);
  bytes.set(json, 4);
  bytes.set(pixels, 4 + json.length);
  return bytes.buffer;
}

const header: CropHeader = {
  width: 2,
  height: 1,
  step: 1,
  rect: { x: 10, y: 20, w: 2, h: 1 },
  rectified: false,
};

test("a reply is its header and its pixels", () => {
  const crop = parse(reply(header, [1, 2, 3, 255, 4, 5, 6, 255]))!;
  expect(crop.header).toEqual(header);
  expect([...crop.rgba]).toEqual([1, 2, 3, 255, 4, 5, 6, 255]);
});

test("an empty reply is no picture", () => {
  expect(parse(new ArrayBuffer(0))).toBeNull();
});

test("a reply cut short, or with pixels that do not match its size, is no picture", () => {
  const whole = reply(header, [1, 2, 3, 255, 4, 5, 6, 255]);
  expect(parse(whole.slice(0, whole.byteLength - 1))).toBeNull();
  expect(parse(whole.slice(0, 6))).toBeNull();
  expect(parse(reply({ ...header, width: 3 }, [1, 2, 3, 255, 4, 5, 6, 255]))).toBeNull();
});

test("the picture is described by its size and what was done to it", () => {
  expect(describe(header)).toBe("2 by 1 pixels");
  expect(describe({ ...header, rectified: true, step: 2 })).toBe("2 by 1 pixels, squared up, every second pixel");
  expect(describe({ ...header, step: 4 })).toBe("2 by 1 pixels, every 4th pixel");
});
