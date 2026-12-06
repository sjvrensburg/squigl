// The engine, as the page sees it: the commands it can send, the events it gets,
// and the shapes of both. These mirror squigl_engine's serde output by hand (only
// the fields the page reads); keep them in step with crates/squigl-engine/src/engine.rs.
import { Channel, invoke } from "@tauri-apps/api/core";
import type { RectifySlice } from "./squareup";

export type Rotation = "none" | "cw90" | "cw180" | "cw270";
export type Facing = "back" | "front";
export type SourceSpec =
  | { kind: "replay"; path: string }
  | { kind: "image"; path: string }
  | { kind: "test-pattern" }
  | { kind: "usb" };

export type DisplayMode =
  | "normal"
  | "grey"
  | "inverted"
  | "yellow-on-black"
  | "white-on-black"
  | "black-on-yellow"
  | "custom";

export interface DisplayConfig {
  mode: DisplayMode;
  ink: [number, number, number];
  paper: [number, number, number];
  contrast: number;
  brightness: number;
  gamma: number;
  threshold: number | null;
}

export interface MagnifierConfig {
  magnification: number;
  max_magnification: number;
  smooth: boolean;
  reading_line: boolean;
}

export type Theme = "dark" | "light" | "high-contrast-yellow" | "high-contrast-white";

export interface DesktopConfig {
  theme: Theme;
  single_key_shortcuts: boolean;
  /** Action to key, for keys moved from their defaults. */
  shortcuts: Record<string, string>;
}

export interface UiConfig {
  scale: number;
  /** The readings' text size, in points. */
  reading_size: number;
  steady_threshold: number;
  wavering_threshold: number;
}

export interface SpeechConfig {
  /** A voice id from the speech slice; null is the system's own choice. */
  voice: string | null;
  /** A multiple of normal speed, 0.5 to 2. */
  rate: number;
  speak_new: boolean;
}

/** How a crop is cleaned up before it is read or shown (squigl_engine::enhance). */
export interface EnhanceConfig {
  mode: "off" | "auto" | "ink";
  /** Which channel carries the ink, in `ink` mode. */
  channel: "min" | "red" | "green" | "blue";
  /** 0 leaves the picture as it is, 1 flattens and stretches it fully. */
  strength: number;
  /** The percentile made black, and the one made white. */
  black_point: number;
  white_point: number;
  gamma: number;
}

/** Which device a built-in model runs on (squigl_engine::transcribe::LocalDevice). */
export type LocalDevice = "auto" | "webgpu" | "cpu";

/** One way to read a picture (squigl_engine::transcribe::BackendConfig). */
export type BackendConfig =
  | {
      kind: "open-ai";
      name: string;
      /** Everything before `/chat/completions`. */
      base_url: string;
      model: string;
      api_key: string | null;
      samples: number;
      temperature: number;
      max_tokens: number;
    }
  | { kind: "hint-api"; name: string; base_url: string; member: string; samples: number }
  | { kind: "local"; name: string; device: LocalDevice; max_tokens: number; max_image_tokens: number };

export interface LayoutConfig {
  enabled: boolean;
  device: LocalDevice;
  /** The lowest score a found block may have, 0 to 1. */
  threshold: number;
}

/** What a model is asked, by what it is shown. */
export interface PromptsConfig {
  crop: string;
  formula: string;
  page: string;
}

/** The settings file; the page edits only these sections and sends the rest back as it came. */
export interface Config {
  enhance: EnhanceConfig;
  backends: BackendConfig[];
  layout: LayoutConfig;
  prompts: PromptsConfig;
  display: DisplayConfig;
  magnifier: MagnifierConfig;
  desktop: DesktopConfig;
  ui: UiConfig;
  speech: SpeechConfig;
  /** The phone on USB: the camera last picked there, by id. */
  phone: { camera: string | null };
  /** The picture squared up: on or not, and whether the gate decides. */
  rectify: { enabled: boolean; gate: boolean };
  [section: string]: unknown;
}

/** Why the picture is not coming, in terms of what a person can do (squigl_engine::stream::Problem). */
export type Problem =
  | "camera-in-use"
  | "file-missing"
  | "usb-no-phone"
  | "usb-switch"
  | "usb-access"
  | "app-silent"
  | "stopped-on-phone"
  | "camera-denied"
  | "other";

export const PROBLEMS: Problem[] = [
  "camera-in-use",
  "file-missing",
  "usb-no-phone",
  "usb-switch",
  "usb-access",
  "app-silent",
  "stopped-on-phone",
  "camera-denied",
  "other",
];

export type StreamStatus =
  | { state: "connecting" }
  | { state: "streaming"; width: number; height: number }
  | { state: "waiting"; reason: string; retry_in_ms: number; problem: Problem | null }
  | { state: "stopped" };

export interface StreamSlice {
  source: SourceSpec;
  status: StreamStatus;
  capabilities: { zoom: boolean; torch: boolean; facing: boolean };
  facing: Facing;
  zoom: number;
  zoom_applied: number;
  zoom_range: [number, number] | null;
  torch: boolean;
  /** The cameras of the phone on USB, and the id of the one in use. */
  cameras: CameraChoice[];
  camera: string | null;
}

/** One camera to pick from (squigl_engine::engine::CameraChoice). */
export interface CameraChoice {
  id: string;
  lens: "back" | "front" | "external";
}

/** A rectangle in view pixels. */
export interface Crop {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** Four corners, clockwise from the top-left. */
export type Quad = [[number, number], [number, number], [number, number], [number, number]];

export interface Selection {
  rect: Crop;
  quad: Quad | null;
}

export interface Stroke {
  points: [number, number][];
  radius: number;
}

export interface CaptureSlice {
  frozen: { seq: number; width: number; height: number } | null;
  rotation: Rotation;
  view: [number, number] | null;
  selection: Selection | null;
  erasures: Stroke[];
}

export interface Block {
  label: string;
  score: number;
  rect: Crop;
  quad: Quad | null;
}

export interface BlocksSlice {
  enabled: boolean;
  detecting: boolean;
  blocks: Block[];
  selected: number | null;
}

export type ReadMode = "crop" | "formula" | "page";

export interface ReadingSlice {
  backends: string[];
  selected: number;
  reading: { backend: string; label: string | null; queued: number } | null;
  results: number;
  history: number;
  mode: ReadMode;
  in_page_order: boolean;
}

export interface VoiceInfo {
  id: string;
  name: string;
  language: string | null;
}

export interface SpeechSlice {
  available: boolean;
  /** The result being said, and the sentence's place in its first reading (UTF-16 units). */
  speaking: { result: number; start: number; end: number } | null;
  paused: boolean;
  /** The page is being read aloud, each block said as it lands. */
  following: boolean;
}

export interface Versioned<T> {
  version: number;
  value: T;
}

export interface Notice {
  text: string;
  level: "info" | "warning" | "error";
}

export type Event =
  | { type: "stream"; data: Versioned<StreamSlice> }
  | { type: "capture"; data: Versioned<CaptureSlice> }
  | { type: "blocks"; data: Versioned<BlocksSlice> }
  | { type: "reading"; data: Versioned<ReadingSlice> }
  | { type: "models"; data: Versioned<unknown> }
  | { type: "config"; data: Versioned<Config> }
  | { type: "rectify"; data: Versioned<RectifySlice> }
  | { type: "speech"; data: Versioned<SpeechSlice> }
  | { type: "voices"; data: Versioned<{ voices: VoiceInfo[] }> }
  | { type: "frame"; data: { seq: number } }
  | { type: "result-appended" | "results-cleared" | "history-appended"; data?: unknown }
  | { type: "notice"; data: Notice };

export type Command =
  | { type: "freeze" }
  | { type: "live" }
  | { type: "set-rotation"; rotation: Rotation }
  | { type: "use-source"; source: SourceSpec }
  | { type: "set-facing"; facing: Facing }
  | { type: "use-camera"; id: string }
  | { type: "set-zoom"; zoom: number }
  | { type: "step-zoom"; steps: number }
  | { type: "set-torch"; on: boolean }
  | { type: "reconnect" }
  | { type: "set-config"; config: Config }
  | { type: "preview-config"; config: Config }
  | { type: "set-rectify"; on: boolean }
  | { type: "recalibrate" }
  | { type: "edit-corners"; on: boolean }
  | { type: "set-corners"; corners: Quad | null }
  | { type: "prepare-model"; name: string }
  | { type: "cancel-model-download"; name: string }
  | { type: "set-selection"; selection: Crop | null }
  | { type: "move-corner"; corner: number; to: [number, number] }
  | { type: "select-block"; index: number }
  | { type: "step-block"; delta: number }
  | { type: "set-block-mode"; on: boolean }
  | { type: "set-erasures"; strokes: Stroke[] }
  | { type: "select-backend"; index: number }
  | { type: "read" }
  | { type: "read-all" }
  | { type: "second-opinion" }
  | { type: "cancel-read" }
  | { type: "clear-results" }
  | { type: "save"; dir: string }
  | { type: "save-history"; dir: string }
  | { type: "speak"; result?: number | null }
  | { type: "read-aloud" }
  | { type: "stop-speaking" }
  | { type: "pause-speaking" }
  | { type: "resume-speaking" }
  | { type: "skip-speech"; delta: number };

export type Reply = "done" | "unchanged";

export function dispatch(command: Command): Promise<Reply> {
  return invoke("dispatch", { command });
}

/** Calls `onEvent` with every slice now, then with every event as it happens. */
export async function subscribe(onEvent: (event: Event) => void): Promise<void> {
  const channel = new Channel<Event>();
  channel.onmessage = onEvent;
  await invoke("subscribe", { channel });
}

export interface Endpoint {
  port: number;
  token: string;
}

export function endpoint(): Promise<Endpoint> {
  return invoke("endpoint");
}

export interface LutReply {
  kind: "tone" | "luma";
  rgba: number[];
}

export function lut(): Promise<LutReply> {
  return invoke("lut");
}

/** Shows an image the page holds as bytes (pasted, or picked with a file input). */
export function openImage(bytes: Uint8Array): Promise<Reply> {
  return invoke("open_image", bytes);
}

/** The prompts every model comparison was made with: what "reset" goes back to. */
export async function defaultPrompts(): Promise<PromptsConfig> {
  return invoke("default_prompts");
}
