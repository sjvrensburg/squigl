import { expect, test } from "vitest";
import { bounded, fresh, KINDS, kindLabel, moved, removed, replaced } from "./backends";

test("a new entry of each kind is of that kind and has a name", () => {
  for (const [kind] of KINDS) {
    const b = fresh(kind);
    expect(b.kind).toBe(kind);
    expect(b.name).not.toBe("");
    expect(kindLabel(kind)).not.toBe("");
  }
});

test("moving an entry keeps the others in order", () => {
  expect(moved(["a", "b", "c"], 0, 1)).toEqual(["b", "a", "c"]);
  expect(moved(["a", "b", "c"], 2, 0)).toEqual(["c", "a", "b"]);
});

test("a move off the list changes nothing", () => {
  const list = ["a", "b"];
  expect(moved(list, 0, -1)).toBe(list);
  expect(moved(list, 1, 2)).toBe(list);
  expect(moved(list, 1, 1)).toBe(list);
});

test("removing and replacing touch one entry", () => {
  expect(removed(["a", "b", "c"], 1)).toEqual(["a", "c"]);
  expect(replaced(["a", "b", "c"], 1, "x")).toEqual(["a", "x", "c"]);
});

test("a number field is held to its range", () => {
  expect(bounded("5", 1, 16, 1)).toBe(5);
  expect(bounded("99", 1, 16, 1)).toBe(16);
  expect(bounded("-3", 1, 16, 1)).toBe(1);
  expect(bounded("2.6", 1, 16, 1)).toBe(3);
  expect(bounded("0.35", 0, 2, 0.7, false)).toBe(0.35);
});

test("an empty or broken number field falls back", () => {
  expect(bounded("", 1, 16, 4)).toBe(4);
  expect(bounded("  ", 1, 16, 4)).toBe(4);
  expect(bounded("abc", 1, 16, 4)).toBe(4);
});
