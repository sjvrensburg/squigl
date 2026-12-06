<script lang="ts">
  // The box as a read will see it: erased, squared up and cleaned up, at the
  // camera's own pixels where they fit. The clean-up controls act on it as they
  // move (and on every read after), so faint writing can be brought out before
  // asking a model. The wheel over the picture, or the two buttons, resize the box.
  import { dispatch, type CaptureSlice, type Config, type EnhanceConfig } from "./lib/engine";
  import { describe, fetchCrop, POINT_SPLIT, RESIZE, type CropHeader } from "./lib/crop";
  import { scaled } from "./lib/selection";

  let { capture, config, tick, onnotice }: {
    capture: CaptureSlice;
    config: Config;
    /** Changes with every new live frame. */
    tick: number;
    onnotice: (text: string) => void;
  } = $props();

  // While live, the picture follows the camera this often at most.
  const LIVE_INTERVAL_MS = 250;
  // Wheel travel that counts as one notch, in CSS pixels.
  const NOTCH = 100;

  let canvas: HTMLCanvasElement;
  let open = $state(true);
  let shown = $state<CropHeader | null>(null);
  let busy = false;
  let stale = false;
  let lastLive = 0;
  let travel = 0;

  async function refresh() {
    if (busy) {
      stale = true;
      return;
    }
    busy = true;
    try {
      do {
        stale = false;
        const crop = await fetchCrop();
        if (!crop || !canvas) {
          shown = null;
          continue;
        }
        const { width, height } = crop.header;
        if (canvas.width !== width) canvas.width = width;
        if (canvas.height !== height) canvas.height = height;
        canvas.getContext("2d")!.putImageData(new ImageData(new Uint8ClampedArray(crop.rgba), width, height), 0, 0);
        shown = crop.header;
      } while (stale);
    } catch (e) {
      onnotice(`Could not show what will be read: ${e}`);
    } finally {
      busy = false;
    }
  }

  // Whatever changes the picture: the box, the capture, what is erased, the clean-up.
  $effect(() => {
    void JSON.stringify([capture.selection, capture.frozen, capture.rotation, capture.erasures, config.enhance]);
    if (open) refresh();
  });

  // And, while live, the camera.
  $effect(() => {
    void tick;
    if (!open || capture.frozen) return;
    const now = performance.now();
    if (now - lastLive < LIVE_INTERVAL_MS) return;
    lastLive = now;
    refresh();
  });

  function enhance<K extends keyof EnhanceConfig>(key: K, value: EnhanceConfig[K]): Config {
    return { ...config, enhance: { ...config.enhance, [key]: value } };
  }

  function preview(next: Config) {
    dispatch({ type: "preview-config", config: next }).catch(() => {});
  }

  async function save(next: Config) {
    try {
      await dispatch({ type: "set-config", config: next });
    } catch (e) {
      onnotice(`Could not save the settings: ${e}`);
    }
  }

  function resize(factor: number) {
    if (!capture.selection || !capture.view) return;
    const box = scaled(capture.selection.rect, factor, capture.view);
    dispatch({ type: "set-selection", selection: box }).catch(() => {});
  }

  function wheel(e: WheelEvent) {
    // Ctrl+wheel is the page's own zoom.
    if (e.ctrlKey) return;
    e.preventDefault();
    travel += e.deltaMode === WheelEvent.DOM_DELTA_PIXEL ? e.deltaY : e.deltaY * NOTCH;
    const notches = Math.trunc(travel / NOTCH);
    if (notches === 0) return;
    travel -= notches * NOTCH;
    // Away from you (up) makes the box smaller: a closer look, as on the picture.
    resize(RESIZE ** notches);
  }

  const e = $derived(config.enhance);
  const summary = $derived(shown ? describe(shown) : "");
</script>

<details class="crop" bind:open>
  <summary>What will be read</summary>
  <canvas
    bind:this={canvas}
    hidden={!shown}
    aria-label={`The box as it will be read: ${summary}`}
    onwheel={wheel}
  ></canvas>
  {#if shown}
    <p class="note">{summary}</p>
  {/if}
  <div class="controls" role="group" aria-label="The box's size">
    <button onclick={() => resize(1 / RESIZE)}>Smaller box</button>
    <button onclick={() => resize(RESIZE)}>Larger box</button>
  </div>
  <div class="knobs" role="group" aria-label="Cleaning up the picture">
    <label>
      Clean up
      <select
        value={e.mode}
        onchange={(ev) => save(enhance("mode", ev.currentTarget.value as EnhanceConfig["mode"]))}
      >
        <option value="off">Not at all</option>
        <option value="auto">Even out the paper, keep the colours</option>
        <option value="ink">The ink alone, in grey</option>
      </select>
    </label>
    {#if e.mode === "ink"}
      <label>
        Look for the ink
        <select
          value={e.channel}
          onchange={(ev) => save(enhance("channel", ev.currentTarget.value as EnhanceConfig["channel"]))}
        >
          <option value="min">In the darkest channel (pencil)</option>
          <option value="red">In red (blue ink)</option>
          <option value="green">In green (pink or purple ink)</option>
          <option value="blue">In blue</option>
        </select>
      </label>
    {/if}
    {#if e.mode !== "off"}
      <label>
        Strength
        <input
          type="range"
          min="0"
          max="1"
          step="0.05"
          value={e.strength}
          aria-valuetext={`${Math.round(e.strength * 100)} per cent`}
          oninput={(ev) => preview(enhance("strength", Number(ev.currentTarget.value)))}
          onchange={(ev) => save(enhance("strength", Number(ev.currentTarget.value)))}
        />
        <output>{Math.round(e.strength * 100)}%</output>
      </label>
      <label>
        Black from
        <input
          type="range"
          min="0"
          max={POINT_SPLIT - 1}
          step="1"
          value={e.black_point}
          aria-valuetext={`the darkest ${e.black_point} per cent`}
          oninput={(ev) => preview(enhance("black_point", Number(ev.currentTarget.value)))}
          onchange={(ev) => save(enhance("black_point", Number(ev.currentTarget.value)))}
        />
        <output>{e.black_point}%</output>
      </label>
      <label>
        White from
        <input
          type="range"
          min={POINT_SPLIT + 1}
          max="100"
          step="1"
          value={e.white_point}
          aria-valuetext={`${e.white_point} per cent`}
          oninput={(ev) => preview(enhance("white_point", Number(ev.currentTarget.value)))}
          onchange={(ev) => save(enhance("white_point", Number(ev.currentTarget.value)))}
        />
        <output>{e.white_point}%</output>
      </label>
      <label>
        Mid-tones
        <input
          type="range"
          min="0.3"
          max="3"
          step="0.05"
          value={e.gamma}
          aria-valuetext={e.gamma.toFixed(2)}
          oninput={(ev) => preview(enhance("gamma", Number(ev.currentTarget.value)))}
          onchange={(ev) => save(enhance("gamma", Number(ev.currentTarget.value)))}
        />
        <output>{e.gamma.toFixed(2)}</output>
      </label>
    {/if}
  </div>
</details>

<style>
  .crop {
    display: grid;
    gap: 0.5rem;
    border: 0.1rem solid var(--edge);
    border-radius: 0.35rem;
    padding: 0.4rem 0.6rem;
  }
  summary {
    font-weight: bold;
    cursor: pointer;
  }
  canvas {
    display: block;
    /* As wide as the pane, small boxes enlarged: this is for looking closely. */
    width: 100%;
    max-height: 40vh;
    object-fit: contain;
    margin: 0.5rem 0;
    background: #000;
    border: 0.1rem solid var(--edge);
  }
  .note {
    margin: 0;
  }
  .controls,
  .knobs {
    display: flex;
    gap: 0.6rem;
    flex-wrap: wrap;
    align-items: center;
    margin-top: 0.4rem;
  }
  .knobs {
    flex-direction: column;
    align-items: stretch;
  }
  label {
    display: flex;
    gap: 0.6rem;
    align-items: center;
    flex-wrap: wrap;
  }
  input[type="range"] {
    flex: 1;
    min-width: 8rem;
  }
</style>
