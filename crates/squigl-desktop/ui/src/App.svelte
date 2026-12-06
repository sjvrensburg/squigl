<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import {
    dispatch,
    endpoint,
    lut,
    openImage,
    subscribe,
    type BlocksSlice,
    type CaptureSlice,
    type Command,
    type Config,
    type DisplayMode,
    type SourceSpec,
    type Event,
    type Quad,
    type ReadingSlice,
    type SpeechSlice,
    type VoiceInfo,
    type StreamSlice,
    type Stroke,
  } from "./lib/engine";
  import type { HistoryEntry, ModelStatus, ReadResult } from "./lib/reading";
  import { coverStrokes } from "./lib/erase";
  import { outline } from "./lib/selection";
  import { SLIDER_STEPS, cameraLabels, fromSlider, toSlider, zoomBounds } from "./lib/camera";
  import { FrameClient, type FrameHeader, type Viewport } from "./lib/frames";
  import { MODES, modeLabel } from "./lib/modes";
  import { Renderer, type FrameRenderer } from "./lib/renderer";
  import { Renderer2D } from "./lib/renderer2d";
  import { keyFor, keyLabel, table, type Action } from "./lib/shortcuts";
  import { pan, turn, zoom, type View } from "./lib/viewport";
  import { startCorners, usable, type RectifySlice } from "./lib/squareup";
  import Connection from "./Connection.svelte";
  import Corners from "./Corners.svelte";
  import SquareUp from "./SquareUp.svelte";
  import Overlay from "./Overlay.svelte";
  import Reading from "./Reading.svelte";
  import Settings from "./Settings.svelte";
  // Lucide's outline icons, drawn in currentColor so they follow the theme.
  import BookOpenText from "@lucide/svelte/icons/book-open-text";
  import Camera from "@lucide/svelte/icons/camera";
  import LayoutPanelTop from "@lucide/svelte/icons/layout-panel-top";
  import Flashlight from "@lucide/svelte/icons/flashlight";
  import FolderOpen from "@lucide/svelte/icons/folder-open";
  import Maximize from "@lucide/svelte/icons/maximize";
  import Palette from "@lucide/svelte/icons/palette";
  import Pause from "@lucide/svelte/icons/pause";
  import Play from "@lucide/svelte/icons/play";
  import RotateCcw from "@lucide/svelte/icons/rotate-ccw";
  import RotateCw from "@lucide/svelte/icons/rotate-cw";
  import Save from "@lucide/svelte/icons/save";
  import Scan from "@lucide/svelte/icons/scan";
  import SettingsIcon from "@lucide/svelte/icons/settings";
  import Smartphone from "@lucide/svelte/icons/smartphone";
  import SwitchCamera from "@lucide/svelte/icons/switch-camera";
  import ZoomIn from "@lucide/svelte/icons/zoom-in";

  // The modes the toolbar cycles through; "custom" is reached in Settings.
  const QUICK_MODES = MODES.filter(([m]) => m !== "custom");

  let canvas: HTMLCanvasElement;
  let fileInput: HTMLInputElement;
  let stream = $state<StreamSlice | null>(null);
  let capture = $state<CaptureSlice | null>(null);
  let config = $state<Config | null>(null);
  let blocks = $state<BlocksSlice | null>(null);
  let reading = $state<ReadingSlice | null>(null);
  let speech = $state<SpeechSlice | null>(null);
  // The picture squared up, and the corners being set by hand while that is on.
  let rectify = $state<RectifySlice | null>(null);
  let cornerDraft = $state<Quad | null>(null);
  let voices = $state.raw<VoiceInfo[]>([]);
  let models = $state<ModelStatus[]>([]);
  // This list's results, as the engine appends them (it says when it empties it).
  let results = $state<ReadResult[]>([]);
  // Every read of the session, oldest first.
  let history = $state<HistoryEntry[]>([]);
  let readingOpen = $state(false);
  // Counts the live frames while the Reading pane is open: what it shows of the
  // box follows the camera.
  let frameTick = $state(0);
  // The readings fill the window (the picture and toolbar out of sight); whether
  // the window was full screen before, to leave it as it was.
  let readingOnly = $state(false);
  let wasFullscreen = false;
  // The erase brush: on or off, and its radius in CSS pixels.
  let erasing = $state(false);
  let brush = $state(12);
  // How many strokes there were before each erasing step, for undo to go back a
  // step (a box is many strokes) rather than a stroke.
  let eraseSteps: number[] = [];
  // Blocks were asked for before the block finder was ready: on once it is.
  let blocksAsked = $state(false);
  let view = $state<View>({ centre: [0.5, 0.5], magnification: 1 });
  // The status on the left says "Starting…"; this is for what happens after.
  let notice = $state("");
  let failure = $state<string | null>(null);
  let settingsOpen = $state(false);
  // What Use phone goes back to.
  const phoneSource: SourceSpec = { kind: "usb" };
  let dropping = $state(false);

  let renderer: FrameRenderer | null = null;
  let client: FrameClient | null = null;
  // A frame is wanted (something changed) while as many as may be are being fetched.
  let wanted = false;
  let firstFrame: (() => void) | null = null;
  // Frames drawn so far (for --dev-stats), and the last one's header.
  let drawn = 0;
  let shown = $state.raw<FrameHeader | null>(null);
  // Milliseconds from asking for each frame to having drawn it (for --dev-stats).
  let fetchTimes: number[] = [];

  const maxMagnification = $derived(config?.magnifier.max_magnification ?? 30);
  // The camera's own zoom and torch, when the source has them.
  const cameraZoom = $derived(zoomBounds(stream));
  const torch = $derived(stream?.capabilities.torch ?? false);
  const frozen = $derived(capture?.frozen != null);
  const keys = $derived(config ? table(config.desktop) : new Map<string, Action>());
  const shortcut = (action: Action) => {
    if (!config) return "";
    const key = keyFor(action, config.desktop);
    return key && keys.get(key) === action ? keyLabel(key) : "";
  };

  const statusText = $derived.by(() => {
    const s = stream?.status;
    if (!s) return "Starting…";
    switch (s.state) {
      case "connecting":
        switch (stream?.source.kind) {
          case "usb":
            return "Looking for the phone…";
          default:
            return "Opening…";
        }
      case "streaming":
        return frozen ? "Frozen" : "Live";
      case "waiting":
        return `${s.reason} — trying again shortly`;
      case "stopped":
        return "Stopped";
    }
  });

  $effect(() => {
    const detector = models.find((m) => m.kind === "detector");
    if (blocksAsked && detector?.phase.phase === "ready" && !blocks?.enabled) {
      blocksAsked = false;
      toggleBlocks();
    }
  });

  // Setting the corners starts from the ones set before, else the engine's guess,
  // else just inside the picture; the draft goes when the setting is over.
  $effect(() => {
    if (rectify?.state.kind !== "editing") {
      cornerDraft = null;
    } else if (!cornerDraft && capture?.view) {
      cornerDraft = rectify.corners ?? rectify.suggested ?? startCorners(capture.view);
    }
  });

  $effect(() => {
    document.documentElement.dataset.theme = config?.desktop.theme ?? "dark";
  });

  function say(text: string) {
    notice = text;
  }

  function viewport(): Viewport {
    return {
      width: canvas.clientWidth,
      height: canvas.clientHeight,
      dpr: window.devicePixelRatio,
      centre: view.centre,
      magnification: view.magnification,
    };
  }

  async function fetchFrame() {
    if (!client || !renderer || client.busy) {
      wanted = true;
      return;
    }
    wanted = false;
    // A layout change the observer was not told of (WebKitGTK skips it for a window
    // that is not being drawn): the canvas takes its place's size before a frame is
    // asked for it.
    const [w, h] = [
      Math.round(canvas.clientWidth * window.devicePixelRatio),
      Math.round(canvas.clientHeight * window.devicePixelRatio),
    ];
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w;
      canvas.height = h;
    }
    try {
      const asked = performance.now();
      const frame = await client.request(viewport(), renderer.wantsLumaOnly ? "luma" : "yuv420");
      if (frame) {
        renderer.show(frame);
        drawn++;
        shown = frame.header;
        fetchTimes.push(performance.now() - asked);
        firstFrame?.();
        firstFrame = null;
      }
    } catch (e) {
      failure = `Lost the picture: ${e}`;
      return;
    }
    if (wanted) fetchFrame();
  }

  async function onEvent(event: Event) {
    switch (event.type) {
      case "stream":
        stream = event.data.value;
        break;
      case "capture":
        capture = event.data.value;
        fetchFrame();
        break;
      case "config": {
        const first = config === null;
        config = event.data.value;
        if (first) view = { ...view, magnification: config.magnifier.magnification };
        renderer?.setSmooth(config.magnifier.smooth);
        renderer?.setLut(await lut());
        fetchFrame();
        break;
      }
      case "frame":
        if (!frozen) fetchFrame();
        if (readingOpen) frameTick += 1;
        break;
      case "blocks":
        blocks = event.data.value;
        break;
      case "reading":
        reading = event.data.value;
        break;
      case "speech":
        speech = event.data.value;
        break;
      case "rectify":
        rectify = event.data.value;
        break;
      case "voices":
        voices = event.data.value.voices;
        break;
      case "models":
        models = (event.data.value as { models: ModelStatus[] }).models;
        break;
      case "result-appended":
        results = [...results, event.data as ReadResult];
        break;
      case "results-cleared":
        results = [];
        break;
      case "history-appended":
        history = [...history, event.data as HistoryEntry];
        break;
      case "notice":
        say(event.data.text);
        break;
    }
  }

  function setView(next: View) {
    view = next;
    fetchFrame();
  }

  async function toggleFreeze() {
    try {
      await dispatch({ type: frozen ? "live" : "freeze" });
      say(frozen ? "Live" : "Frozen");
    } catch (e) {
      say(String(e));
    }
  }

  async function rotate(quarterTurns: number) {
    const rotation = turn(capture?.rotation ?? "none", quarterTurns);
    await dispatch({ type: "set-rotation", rotation });
    setView({ ...view, centre: [0.5, 0.5] });
    say(`Turned ${quarterTurns > 0 ? "right" : "left"}`);
  }

  async function setConfig(next: Config) {
    try {
      await dispatch({ type: "set-config", config: next });
    } catch (e) {
      say(`Could not save the settings: ${e}`);
    }
  }

  async function setMode(mode: DisplayMode) {
    if (!config) return;
    await setConfig({ ...config, display: { ...config.display, mode } });
    say(modeLabel(mode));
  }

  async function toggleReadingLine() {
    if (!config) return;
    const on = !config.magnifier.reading_line;
    await setConfig({ ...config, magnifier: { ...config.magnifier, reading_line: on } });
    say(on ? "Reading line on" : "Reading line off");
  }

  async function setCameraZoom(next: number) {
    try {
      await dispatch({ type: "set-zoom", zoom: next });
    } catch (e) {
      say(String(e));
    }
  }

  async function stepCameraZoom(steps: number) {
    if (!cameraZoom) return;
    try {
      if ((await dispatch({ type: "step-zoom", steps })) === "unchanged") {
        say(steps > 0 ? "The camera is at its closest" : "The camera is at its widest");
      }
    } catch (e) {
      say(String(e));
    }
  }

  async function toggleTorch() {
    if (!torch || !stream) return;
    const on = !stream.torch;
    try {
      await dispatch({ type: "set-torch", on });
      say(on ? "Torch on" : "Torch off");
    } catch (e) {
      say(String(e));
    }
  }

  /** A reading command: the pane opens to show what comes of it. */
  async function readCommand(command: Command) {
    readingOpen = true;
    try {
      await dispatch(command);
    } catch (e) {
      say(String(e));
    }
  }

  async function toggleSquareUp() {
    const on = !(rectify?.enabled ?? false);
    await command({ type: "set-rectify", on });
    say(on ? "Squaring up" : "Squaring up off");
  }

  async function useCorners() {
    if (cornerDraft) await command({ type: "set-corners", corners: cornerDraft });
  }

  async function toggleBlocks() {
    const on = !(blocks?.enabled ?? false);
    try {
      if ((await dispatch({ type: "set-block-mode", on })) === "done") {
        say(on ? "Finding blocks" : "Blocks off");
      } else if (on) {
        // Not ready: the pane offers to get it ready, and blocks come on when it is.
        blocksAsked = true;
        readingOpen = true;
      }
    } catch (e) {
      say(String(e));
    }
  }

  async function command(c: Command) {
    try {
      await dispatch(c);
    } catch (e) {
      say(String(e));
    }
  }

  async function toggleErasing() {
    erasing = !erasing;
    say(erasing ? "Erase brush on: paint over what should not be read" : "Erase brush off");
  }

  /** Adds an erasing step's strokes to the capture's (a live picture is captured). */
  async function erase(added: Stroke[]) {
    // A picture of its own starts with none.
    const strokes = frozen ? (capture?.erasures ?? []) : [];
    if (strokes.length === 0) eraseSteps = [];
    eraseSteps.push(strokes.length);
    await command({ type: "set-erasures", strokes: [...strokes, ...added] });
  }

  /** The keyboard's erasing: everything inside the box (a block picked with the block keys, say). */
  async function eraseBox() {
    const sel = capture?.selection;
    if (!sel) {
      say("Draw a box or pick a block first");
      return;
    }
    await erase(coverStrokes(outline(sel)));
    say("Box erased");
  }

  async function undoErase() {
    const strokes = frozen ? (capture?.erasures ?? []) : [];
    if (strokes.length === 0) {
      say("Nothing to undo");
      return;
    }
    let keep = eraseSteps.pop() ?? strokes.length - 1;
    if (keep >= strokes.length) keep = strokes.length - 1;
    await command({ type: "set-erasures", strokes: strokes.slice(0, keep) });
    say("Undone");
  }

  async function toggleReadingOnly() {
    const w = getCurrentWindow();
    readingOnly = !readingOnly;
    if (readingOnly) readingOpen = true;
    try {
      if (readingOnly) {
        wasFullscreen = await w.isFullscreen();
        if (!wasFullscreen) await w.setFullscreen(true);
      } else if (!wasFullscreen) {
        await w.setFullscreen(false);
      }
    } catch (e) {
      say(`Could not change full screen: ${e}`);
    }
  }

  async function toggleFullscreen() {
    const w = getCurrentWindow();
    await w.setFullscreen(!(await w.isFullscreen()));
  }

  async function openBytes(bytes: Uint8Array, what: string) {
    try {
      await openImage(bytes);
      setView({ centre: [0.5, 0.5], magnification: 1 });
    } catch (e) {
      say(`Could not open ${what}: ${e}`);
    }
  }

  async function onFilePicked() {
    const file = fileInput.files?.[0];
    if (file) await openBytes(new Uint8Array(await file.arrayBuffer()), file.name);
    fileInput.value = "";
  }

  async function onPaste(e: ClipboardEvent) {
    const item = [...(e.clipboardData?.items ?? [])].find((i) => i.type.startsWith("image/"));
    const file = item?.getAsFile();
    if (!file) return;
    e.preventDefault();
    await openBytes(new Uint8Array(await file.arrayBuffer()), "the pasted image");
  }

  const FINE_PAN: Partial<Record<Action, [number, number]>> = {
    "pan-left": [-0.1, 0],
    "pan-right": [0.1, 0],
    "pan-up": [0, -0.1],
    "pan-down": [0, 0.1],
  };

  /** The box (or, with none, the whole picture) at the camera's own pixels, as a PNG. */
  async function savePicture() {
    try {
      await dispatch({ type: "save", dir: await invoke<string>("save_dir") });
    } catch (e) {
      say(`Could not save the picture: ${e}`);
    }
  }

  function run(action: Action) {
    const step = 0.25;
    switch (action) {
      case "freeze":
        return toggleFreeze();
      case "rotate-cw":
        return rotate(1);
      case "rotate-ccw":
        return rotate(-1);
      case "zoom-in":
        return setView(zoom(view, 1, maxMagnification));
      case "zoom-out":
        return setView(zoom(view, -1, maxMagnification));
      case "zoom-reset":
        return setView({ centre: [0.5, 0.5], magnification: 1 });
      case "pan-left":
        return setView(pan(view, -step, 0));
      case "pan-right":
        return setView(pan(view, step, 0));
      case "pan-up":
        return setView(pan(view, 0, -step));
      case "pan-down":
        return setView(pan(view, 0, step));
      case "next-mode": {
        const i = QUICK_MODES.findIndex(([m]) => m === config?.display.mode);
        return setMode(QUICK_MODES[(i + 1) % QUICK_MODES.length]![0]);
      }
      case "reading-line":
        return toggleReadingLine();
      case "camera-zoom-in":
        return stepCameraZoom(4);
      case "camera-zoom-out":
        return stepCameraZoom(-4);
      case "torch":
        return toggleTorch();
      case "reading-pane":
        if (readingOnly) return toggleReadingOnly();
        readingOpen = !readingOpen;
        return;
      case "reading-only":
        return toggleReadingOnly();
      case "erase-brush":
        return toggleErasing();
      case "erase-box":
        return eraseBox();
      case "undo-erase":
        return undoErase();
      case "speak":
        return readCommand({ type: "speak" });
      case "read-aloud":
        return readCommand({ type: "read-aloud" });
      case "pause-speech":
        if (!speech?.speaking && !speech?.paused) return;
        return command({ type: speech.paused ? "resume-speaking" : "pause-speaking" });
      case "stop-speech":
        return command({ type: "stop-speaking" });
      case "next-spoken":
        return command({ type: "skip-speech", delta: 1 });
      case "previous-spoken":
        return command({ type: "skip-speech", delta: -1 });
      case "read":
        return readCommand({ type: "read" });
      case "read-all":
        return readCommand({ type: "read-all" });
      case "second-opinion":
        return readCommand({ type: "second-opinion" });
      case "block-mode":
        return toggleBlocks();
      case "next-block":
        return command({ type: "step-block", delta: 1 });
      case "previous-block":
        return command({ type: "step-block", delta: -1 });
      case "clear-selection":
        // Escape leaves what is in the way first: the readings-only view, the brush.
        if (readingOnly) return toggleReadingOnly();
        if (erasing) return toggleErasing();
        if (rectify?.state.kind === "editing") return command({ type: "edit-corners", on: false });
        return command({ type: "set-selection", selection: null });
      case "square-up":
        return void toggleSquareUp();
      case "square-up-again":
        return command({ type: "recalibrate" });
      case "set-corners":
        if (!rectify?.enabled) return;
        return command({ type: "edit-corners", on: rectify.state.kind !== "editing" });
      case "save-picture":
        return void savePicture();
      case "fullscreen":
        return toggleFullscreen();
      case "settings":
        settingsOpen = true;
        return;
    }
  }

  function onKey(e: KeyboardEvent) {
    // Keys belong to a focused control or an open dialog; the shortcuts are for
    // the picture.
    const target = e.target as HTMLElement;
    if (settingsOpen) return;
    // Escape means nothing to a button, so it still leaves a mode from one.
    const control = target.closest("input, select, textarea, button, dialog");
    if (control && !(e.key === "Escape" && control.tagName === "BUTTON")) return;
    if (e.ctrlKey || e.altKey || e.metaKey) return;
    const action = keys.get(e.key);
    if (!action) return;
    e.preventDefault();
    // Shift with a move is a finer step of it.
    const fine = FINE_PAN[action];
    if (e.shiftKey && fine) {
      setView(pan(view, fine[0], fine[1]));
      return;
    }
    run(action);
  }

  /** Development aids (hidden flags): press keys, report the frame rate, then save the picture and quit. */
  async function runDevOptions() {
    const dev = await invoke<{ keys: string[]; snapshot_after_ms: number | null; stats: boolean }>(
      "dev_options",
    );
    if (dev.stats) {
      let last = drawn;
      setInterval(() => {
        const rate = (drawn - last) / 5;
        last = drawn;
        const times = fetchTimes.sort((a, b) => a - b);
        fetchTimes = [];
        const at = (q: number) => (times[Math.floor(q * (times.length - 1))] ?? 0).toFixed(1);
        invoke("page_log", {
          level: "info",
          message: `drew ${rate.toFixed(1)} frames/s; request to drawn ${at(0.5)} ms median, ${at(0.95)} ms 95th percentile`,
        });
      }, 5000);
    }
    if (dev.keys.length === 0 && dev.snapshot_after_ms === null) return;
    const started = performance.now();
    await new Promise<void>((ok) => (firstFrame = ok));
    for (const key of dev.keys) {
      await new Promise((ok) => setTimeout(ok, 500));
      const name = key === "Space" ? " " : key;
      canvas.dispatchEvent(new KeyboardEvent("keydown", { key: name, bubbles: true }));
    }
    if (dev.snapshot_after_ms === null) return;
    const left = dev.snapshot_after_ms - (performance.now() - started);
    await new Promise((ok) => setTimeout(ok, Math.max(left, 0)));
    // Drawn and read in one task, so the drawing buffer still holds the picture.
    renderer?.draw();
    const base64 = canvas.toDataURL("image/png").split(",")[1] ?? "";
    const png = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
    await invoke("dev_save_snapshot", png);
  }

  /**
   * For --dev-probe: what a WebDriver test reads. `sample` takes points as
   * fractions of the view and gives, for each, the view pixel there, the colour
   * drawn at its centre on the canvas, and the engine's reference for it.
   */
  function installProbe() {
    (window as unknown as { squiglProbe: object }).squiglProbe = {
      renderer: () => (renderer instanceof Renderer ? "webgl2" : "canvas2d"),
      drawn: () => drawn,
      header: () => shown,
      erasures: () => capture?.erasures ?? [],
      async sample(points: [number, number][]) {
        const header = shown;
        const r = renderer;
        if (!header || !r) return null;
        const [vw, vh] = header.view;
        const { origin, scale } = header.placement;
        const at = points.map(([fx, fy]) => {
          const view: [number, number] = [
            Math.min(Math.floor(fx * vw), vw - 1),
            Math.min(Math.floor(fy * vh), vh - 1),
          ];
          const canvasAt: [number, number] = [
            Math.floor((view[0] + 0.5 - origin[0]) * scale),
            Math.floor((view[1] + 0.5 - origin[1]) * scale),
          ];
          return { view, canvas: canvasAt, drawn: r.pixel(...canvasAt) };
        });
        const expected = await invoke<([number, number, number] | null)[]>("dev_reference", {
          points: at.map((p) => p.view),
        });
        return at.map((p, i) => ({ ...p, expected: expected[i] }));
      },
    };
  }

  /** WebGL2 if there is one (and --dev-canvas2d is not given), else Canvas2D. */
  async function makeRenderer(): Promise<FrameRenderer> {
    const dev = await invoke<{ canvas2d: boolean; probe: boolean }>("dev_options");
    if (dev.probe) installProbe();
    if (!dev.canvas2d) {
      try {
        return new Renderer(canvas);
      } catch (e) {
        console.warn(`WebGL2 unavailable, drawing with Canvas2D: ${e}`);
      }
    }
    say("Using the slower drawing: this computer's graphics offer no WebGL2");
    return new Renderer2D(canvas);
  }

  onMount(() => {
    const resize = () => {
      canvas.width = Math.round(canvas.clientWidth * window.devicePixelRatio);
      canvas.height = Math.round(canvas.clientHeight * window.devicePixelRatio);
      renderer?.draw();
      fetchFrame();
    };
    // The observer follows layout changes; it is not alone, since WebKitGTK does not
    // run it for a window that is not being drawn (behind another, minimised).
    resize();
    const observer = new ResizeObserver(resize);
    observer.observe(canvas);
    window.addEventListener("resize", resize);
    // A lost WebGL context comes back by itself if asked; the renderer is then rebuilt.
    canvas.addEventListener("webglcontextlost", (e) => {
      e.preventDefault();
      say("The graphics were reset; restoring the picture…");
    });
    canvas.addEventListener("webglcontextrestored", async () => {
      renderer = new Renderer(canvas);
      if (config) {
        renderer.setSmooth(config.magnifier.smooth);
        renderer.setLut(await lut());
      }
      fetchFrame();
    });
    // A file dropped on the window: an image is shown, a recording played.
    const unlisten = getCurrentWebview().onDragDropEvent((event) => {
      const p = event.payload;
      if (p.type === "enter" || p.type === "over") dropping = true;
      else if (p.type === "leave") dropping = false;
      else if (p.type === "drop") {
        dropping = false;
        const path = p.paths[0];
        if (path) {
          const source = path.toLowerCase().endsWith(".sqrec")
            ? ({ kind: "replay", path } as const)
            : ({ kind: "image", path } as const);
          dispatch({ type: "use-source", source }).catch((e) => say(String(e)));
          setView({ centre: [0.5, 0.5], magnification: 1 });
        }
      }
    });
    (async () => {
      renderer = await makeRenderer();
      client = new FrameClient(await endpoint());
      await subscribe(onEvent);
      fetchFrame();
      await runDevOptions();
    })().catch((e) => (failure = String(e)));
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", resize);
      unlisten.then((f) => f());
    };
  });
</script>

<svelte:window onkeydown={onKey} onpaste={onPaste} />

<main>
  <header hidden={readingOnly}>
    <button onclick={toggleFreeze} aria-pressed={frozen}>
      {#if frozen}<Play class="icon" />{:else}<Pause class="icon" />{/if}
      <span class="long">{frozen ? "Live" : "Freeze"}</span> <kbd>{shortcut("freeze")}</kbd>
    </button>
    <button onclick={() => rotate(-1)}>
      <RotateCcw class="icon" /><span class="long">Rotate left</span>
      <kbd>{shortcut("rotate-ccw")}</kbd>
    </button>
    <button onclick={() => rotate(1)}>
      <RotateCw class="icon" /><span class="long">Rotate right</span>
      <kbd>{shortcut("rotate-cw")}</kbd>
    </button>
    <label>
      <ZoomIn class="icon" /><span class="named">Magnification</span>
      <input
        type="range"
        min="1"
        max={maxMagnification}
        step="0.25"
        value={view.magnification}
        oninput={(e) => setView({ ...view, magnification: Number(e.currentTarget.value) })}
      />
      <output>{view.magnification.toFixed(1)}×</output>
    </label>
    <label>
      <Palette class="icon" /><span class="named">Colours</span>
      <select
        value={config?.display.mode ?? "normal"}
        onchange={(e) => setMode(e.currentTarget.value as DisplayMode)}
      >
        {#each MODES as [mode, label]}
          <option value={mode}>{label}</option>
        {/each}
      </select>
    </label>
    {#if stream && stream.cameras.length > 1}
      <label>
        <SwitchCamera class="icon" /><span class="named">Camera</span>
        <select
          value={stream.camera ?? ""}
          onchange={(e) =>
            dispatch({ type: "use-camera", id: e.currentTarget.value }).catch((e) => say(String(e)))}
        >
          {#each cameraLabels(stream.cameras) as camera}
            <option value={camera.id}>{camera.label}</option>
          {/each}
        </select>
      </label>
    {/if}
    {#if cameraZoom && stream}
      <label>
        <Camera class="icon" /><span class="named">Camera zoom</span>
        <input
          type="range"
          min="0"
          max={SLIDER_STEPS}
          step="1"
          value={toSlider(stream.zoom, cameraZoom)}
          aria-valuetext={`${stream.zoom.toFixed(1)} times`}
          oninput={(e) => setCameraZoom(fromSlider(Number(e.currentTarget.value), cameraZoom))}
        />
        <output>{stream.zoom.toFixed(1)}×</output>
      </label>
    {/if}
    {#if torch && stream}
      <button onclick={toggleTorch} aria-pressed={stream.torch}>
        <Flashlight class="icon" /><span class="long">Torch</span>
        <kbd>{shortcut("torch")}</kbd>
      </button>
    {/if}
    <label class="button">
      <FolderOpen class="icon" /><span class="long">Open image…</span>
      <input
        bind:this={fileInput}
        type="file"
        accept="image/*"
        class="hidden"
        onchange={onFilePicked}
      />
    </label>
    {#if stream && stream.source.kind !== phoneSource.kind}
      <button onclick={() => dispatch({ type: "use-source", source: phoneSource })}>
        <Smartphone class="icon" /><span class="long">Use phone</span>
      </button>
    {/if}
    <button onclick={toggleSquareUp} aria-pressed={rectify?.enabled ?? false}>
      <Scan class="icon" /><span class="long">Square up</span>
      <kbd>{shortcut("square-up")}</kbd>
    </button>
    {#if models.some((m) => m.kind === "detector")}
      <button onclick={toggleBlocks} aria-pressed={blocks?.enabled ?? false}>
        <LayoutPanelTop class="icon" /><span class="long">Blocks</span>
        <kbd>{shortcut("block-mode")}</kbd>
      </button>
    {/if}
    <button onclick={() => (readingOpen = !readingOpen)} aria-pressed={readingOpen}>
      <BookOpenText class="icon" /><span class="long">Reading</span>
      <kbd>{shortcut("reading-pane")}</kbd>
    </button>
    <button onclick={savePicture}>
      <Save class="icon" /><span class="long">Save picture</span>
      <kbd>{shortcut("save-picture")}</kbd>
    </button>
    <button onclick={() => (settingsOpen = true)}>
      <SettingsIcon class="icon" /><span class="long">Settings</span>
      <kbd>{shortcut("settings")}</kbd>
    </button>
    <button onclick={toggleFullscreen}>
      <Maximize class="icon" /><span class="long">Full screen</span>
      <kbd>{shortcut("fullscreen")}</kbd>
    </button>
  </header>

  {#if rectify?.enabled && !readingOnly}
    <SquareUp
      {rectify}
      model={models.find((m) => m.kind === "geometry") ?? null}
      usable={cornerDraft ? usable(cornerDraft) : false}
      again={shortcut("square-up-again")}
      run={command}
      onuse={useCorners}
    />
  {/if}
  <div class="workspace" class:with-reading={readingOpen} class:reading-only={readingOnly}>
  <div class="picture">
    <canvas bind:this={canvas} tabindex="0" aria-label="Magnified camera picture"></canvas>
    {#if cornerDraft}
      <Corners
        placement={shown?.placement ?? null}
        view={capture?.view ?? null}
        dpr={window.devicePixelRatio}
        corners={cornerDraft}
        usable={usable(cornerDraft)}
        onchange={(c) => (cornerDraft = c)}
      />
    {:else}
    <Overlay
      placement={shown?.placement ?? null}
      view={capture?.view ?? null}
      dpr={window.devicePixelRatio}
      selection={capture?.selection ?? null}
      {blocks}
      brush={erasing ? brush : null}
      onerase={(stroke) => erase([stroke])}
      spoken={speech?.speaking ? (results[speech.speaking.result]?.selection ?? null) : null}
      onnotice={say}
    />
    {/if}
    {#if config?.magnifier.reading_line}
      <div class="reading-line" aria-hidden="true"></div>
    {/if}
    {#if stream?.status.state === "waiting" && stream.status.problem}
      <Connection
        problem={stream.status.problem}
        reason={stream.status.reason}
        onopen={() => fileInput.click()}
      />
    {/if}
    {#if dropping}
      <div class="drop" aria-hidden="true">Drop an image or a recording to open it</div>
    {/if}
  </div>
  {#if readingOpen}
    <Reading
      {reading}
      {blocks}
      {capture}
      tick={frameTick}
      {models}
      {results}
      {history}
      {config}
      shortcut={(a) => shortcut(a)}
      {blocksAsked}
      erase={{ on: erasing, brush, strokes: capture?.erasures.length ?? 0, box: capture?.selection != null }}
      {speech}
      {readingOnly}
      onaction={run}
      onbrush={(r) => (brush = r)}
      onnotice={say}
    />
  {/if}
  </div>

  <footer>
    <span>{statusText}</span>
    <span role="status" aria-live="polite">{notice}</span>
  </footer>

  {#if failure}
    <p class="failure" role="alert">{failure}</p>
  {/if}
</main>

{#if config}
  <Settings {config} {speech} {voices} bind:open={settingsOpen} onnotice={say} />
{/if}

<style>
  /* Themes: every colour comes from these. */
  :global(:root) {
    --bg: #000;
    --panel: #161616;
    --text: #fff;
    --control: #262626;
    --edge: #8a8a8a;
    --focus: #ffd400;
    --line: #ffd400;
  }
  :global(:root[data-theme="light"]) {
    --bg: #fff;
    --panel: #f2f2f2;
    --text: #000;
    --control: #fff;
    --edge: #555;
    --focus: #0050c8;
    --line: #c00000;
  }
  :global(:root[data-theme="high-contrast-yellow"]) {
    --bg: #000;
    --panel: #000;
    --text: #ffff00;
    --control: #000;
    --edge: #ffff00;
    --focus: #00ffff;
    --line: #ffff00;
  }
  :global(:root[data-theme="high-contrast-white"]) {
    --bg: #000;
    --panel: #000;
    --text: #fff;
    --control: #000;
    --edge: #fff;
    --focus: #ffff00;
    --line: #fff;
  }
  :global(html, body) {
    margin: 0;
    height: 100%;
    background: var(--bg);
    color: var(--text);
    font: 1.125rem/1.4 system-ui, sans-serif;
  }
  main {
    /* The toolbar, the squaring-up bar when it is there, the picture (which takes
       what is left), the status. */
    display: flex;
    flex-direction: column;
    height: 100vh;
  }
  header,
  footer {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem 1rem;
    align-items: center;
    padding: 0.5rem 0.75rem;
    background: var(--panel);
  }
  footer {
    justify-content: space-between;
  }
  :global(button, select, input) {
    font: inherit;
    color: var(--text);
  }
  :global(button),
  :global(select),
  .button {
    padding: 0.35rem 0.75rem;
    border: 0.15rem solid var(--edge);
    border-radius: 0.35rem;
    background: var(--control);
    color: var(--text);
    cursor: pointer;
  }
  /* WebKitGTK draws a native select in the GTK theme's colours, whatever these
     say (white on light grey), so it draws its own, arrow and all. */
  :global(select) {
    appearance: none;
    padding-right: 1.8em;
    background-image:
      linear-gradient(45deg, transparent 50%, currentColor 50%),
      linear-gradient(135deg, currentColor 50%, transparent 50%);
    background-position:
      calc(100% - 1.1em) 55%,
      calc(100% - 0.75em) 55%;
    background-size: 0.35em 0.35em;
    background-repeat: no-repeat;
  }
  :global(select option) {
    background: var(--control);
    color: var(--text);
  }
  .button:focus-within {
    outline: 0.2rem solid var(--focus);
    outline-offset: 0.15rem;
  }
  :global(kbd) {
    font-size: 0.8em;
    opacity: 0.85;
  }
  :global(kbd:empty) {
    display: none;
  }
  :global(:focus-visible) {
    outline: 0.2rem solid var(--focus);
    outline-offset: 0.15rem;
  }
  .workspace {
    display: grid;
    grid-template-columns: 1fr;
    grid-template-rows: minmax(0, 1fr);
    flex: 1 1 0;
    min-height: 0;
  }
  /* The readings beside the picture, or under it in a narrow window. */
  .workspace.with-reading {
    grid-template-columns: minmax(0, 1fr) minmax(18rem, 38%);
  }
  @media (max-width: 48rem) {
    .workspace.with-reading {
      grid-template-columns: 1fr;
      grid-template-rows: minmax(0, 1fr) minmax(0, 45%);
    }
  }
  .picture {
    position: relative;
    min-height: 0;
    background: #000;
  }
  /* Readings only: the pane takes the window; the picture stays laid out (so its
     canvas keeps a size) but out of sight and out of reach. */
  .workspace.reading-only {
    position: relative;
    grid-template-columns: 1fr;
    grid-template-rows: 1fr;
  }
  .workspace.reading-only .picture {
    position: absolute;
    inset: 0;
    visibility: hidden;
  }
  header[hidden] {
    display: none;
  }
  canvas {
    width: 100%;
    height: 100%;
    display: block;
  }
  .reading-line {
    position: absolute;
    left: 0;
    right: 0;
    top: 50%;
    height: 0.25rem;
    margin-top: -0.125rem;
    background: var(--line);
    box-shadow: 0 0 0 0.1rem #000;
    pointer-events: none;
  }
  .drop {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    font-size: 2rem;
    background: rgb(0 0 0 / 0.75);
    color: #fff;
    pointer-events: none;
  }
  .hidden {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
  }
  /* Icons sit with their labels, in the text's colour and at its size. */
  header :global(.icon) {
    width: 1.25em;
    height: 1.25em;
    vertical-align: -0.25em;
    margin-right: 0.35em;
    flex: none;
  }
  /* What the icon already says: a name for assistive tech, out of sight. */
  .named {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
  /* The slider draws itself too: a native one is GTK's, a faint track on dark. */
  input[type="range"] {
    appearance: none;
    background: transparent;
    height: 1.6rem;
    vertical-align: middle;
  }
  input[type="range"]::-webkit-slider-runnable-track {
    height: 0.35rem;
    border-radius: 0.2rem;
    background: var(--edge);
  }
  input[type="range"]::-webkit-slider-thumb {
    appearance: none;
    width: 1.2rem;
    height: 1.2rem;
    margin-top: -0.425rem;
    border-radius: 50%;
    border: 0.15rem solid var(--panel);
    background: var(--text);
  }
  /* In a small window -- a small screen, or large text -- the icons stand alone:
     the labels stay for screen readers and OS magnifiers, only out of sight, so
     every control keeps its full name; the text keeps the size chosen. */
  @media (max-width: 48rem), (max-height: 28rem) {
    .long {
      position: absolute;
      width: 1px;
      height: 1px;
      overflow: hidden;
      clip-path: inset(50%);
      white-space: nowrap;
    }
    header :global(.icon) {
      margin-right: 0;
    }
    /* The slider's and the select's icons are labels; the room goes to the picture. */
    header label:not(.button) > :global(.icon) {
      display: none;
    }
    :global(kbd) {
      display: none;
    }
    header,
    footer {
      gap: 0.25rem 0.3rem;
      padding: 0.25rem 0.4rem;
    }
    header :global(button),
    header :global(select),
    .button {
      padding: 0.15rem 0.35rem;
    }
    header :global(select) {
      padding-right: 1.8em;
    }
    input[type="range"] {
      width: 5rem;
    }
  }
  .failure {
    position: fixed;
    inset: auto 1rem 4rem 1rem;
    margin: 0;
    padding: 1rem;
    background: #600;
    color: #fff;
    border: 0.15rem solid #f88;
  }
</style>
