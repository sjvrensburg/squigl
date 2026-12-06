// The reading models in the settings: making one, and the list edits. Pure, so
// the dialog only decides what to draw.
import type { BackendConfig, LocalDevice } from "./engine";

export type Kind = BackendConfig["kind"];

/** The kinds in the order they are offered, with what a person calls them. */
export const KINDS: [Kind, string][] = [
  ["local", "Built-in GLM-OCR"],
  ["open-ai", "OpenAI-compatible server"],
  ["hint-api", "halo-workbench hint API"],
];

export const kindLabel = (kind: Kind) => KINDS.find(([k]) => k === kind)![1];

export const DEVICES: [LocalDevice, string][] = [
  ["auto", "Automatic (graphics card, else processor)"],
  ["webgpu", "Graphics card (WebGPU)"],
  ["cpu", "Processor"],
];

/** A new entry of a kind, filled in as far as squigl can guess. */
export function fresh(kind: Kind): BackendConfig {
  switch (kind) {
    case "open-ai":
      return {
        kind,
        name: "New server",
        base_url: "http://127.0.0.1:8080/v1",
        model: "",
        api_key: null,
        samples: 1,
        temperature: 0,
        max_tokens: 1024,
      };
    case "hint-api":
      return { kind, name: "Workbench", base_url: "http://127.0.0.1:8093", member: "glm-ocr", samples: 3 };
    case "local":
      return { kind, name: "GLM-OCR (built in)", device: "auto", max_tokens: 1024, max_image_tokens: 2048 };
  }
}

/** The list with entry `from` moved to `to`; unchanged when either is off the list. */
export function moved<T>(list: T[], from: number, to: number): T[] {
  if (from === to || from < 0 || to < 0 || from >= list.length || to >= list.length) return list;
  const next = [...list];
  next.splice(to, 0, ...next.splice(from, 1));
  return next;
}

export const removed = <T>(list: T[], index: number): T[] => list.filter((_, i) => i !== index);

export const replaced = <T>(list: T[], index: number, item: T): T[] =>
  list.map((old, i) => (i === index ? item : old));

/**
 * What a number field holds, as a setting: within its range, whole if `whole`,
 * and `fallback` when the field is empty or not a number.
 */
export function bounded(text: string, min: number, max: number, fallback: number, whole = true): number {
  const n = Number(text);
  if (text.trim() === "" || !Number.isFinite(n)) return fallback;
  const clamped = Math.min(max, Math.max(min, n));
  return whole ? Math.round(clamped) : clamped;
}
