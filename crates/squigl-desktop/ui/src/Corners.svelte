<script lang="ts">
  // Over the raw picture while its corners are being set by hand: the outline they
  // make and a handle on each. A handle is dragged, or focused and moved with the
  // arrow keys (Shift for a pixel at a time).
  import type { Quad } from "./lib/engine";
  import { toCanvas, toView, type Placement } from "./lib/selection";
  import { CORNER_NAMES, withCorner } from "./lib/squareup";

  let {
    placement,
    view,
    dpr,
    corners,
    usable,
    onchange,
  }: {
    placement: Placement | null;
    view: [number, number] | null;
    dpr: number;
    corners: Quad;
    usable: boolean;
    onchange: (corners: Quad) => void;
  } = $props();

  let svg: SVGSVGElement;
  let dragging = $state<number | null>(null);

  const screen = $derived(
    placement ? corners.map((c) => toCanvas(placement, dpr, c)) : corners.map(() => [0, 0] as [number, number]),
  );

  function down(e: PointerEvent, i: number) {
    if (e.button !== 0) return;
    dragging = i;
    svg.setPointerCapture(e.pointerId);
    e.preventDefault();
  }

  function move(e: PointerEvent) {
    if (dragging === null || !placement || !view) return;
    const r = svg.getBoundingClientRect();
    onchange(withCorner(corners, dragging, toView(placement, dpr, [e.clientX - r.left, e.clientY - r.top]), view));
  }

  function key(e: KeyboardEvent, i: number) {
    const dir: Record<string, [number, number]> = {
      ArrowLeft: [-1, 0],
      ArrowRight: [1, 0],
      ArrowUp: [0, -1],
      ArrowDown: [0, 1],
    };
    const d = dir[e.key];
    if (!d || !view) return;
    // The picture's own keys (panning) are not for a handle.
    e.preventDefault();
    e.stopPropagation();
    const step = e.shiftKey ? 1 : Math.max(Math.round(Math.max(view[0], view[1]) / 100), 1);
    const [x, y] = corners[i]!;
    onchange(withCorner(corners, i, [x + d[0] * step, y + d[1] * step], view));
  }
</script>

<svg
  bind:this={svg}
  class="corners"
  class:unusable={!usable}
  onpointermove={move}
  onpointerup={() => (dragging = null)}
  onpointercancel={() => (dragging = null)}
  role="group"
  aria-label="The page's corners"
>
  {#if placement}
    <polygon class="under" points={screen.map((p) => p.join(",")).join(" ")} />
    <polygon class="line" points={screen.map((p) => p.join(",")).join(" ")} />
    {#each screen as p, i}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <g
        class="handle"
        tabindex="0"
        role="button"
        aria-label="{CORNER_NAMES[i]} corner: drag it, or move it with the arrow keys"
        onpointerdown={(e) => down(e, i)}
        onkeydown={(e) => key(e, i)}
      >
        <circle class="reach" cx={p[0]} cy={p[1]} r="22" />
        <circle class="dot" cx={p[0]} cy={p[1]} r="9" />
        <text x={p[0]} y={p[1]} dy="0.35em" text-anchor="middle" aria-hidden="true">{i + 1}</text>
      </g>
    {/each}
  {/if}
</svg>

<style>
  .corners {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    touch-action: none;
  }
  polygon {
    fill: none;
  }
  .under {
    stroke: rgb(0 0 0 / 0.8);
    stroke-width: 6;
  }
  .line {
    stroke: var(--line, #ffd400);
    stroke-width: 3;
  }
  /* Corners that cannot be used: dashed as well as another colour. */
  .unusable .line {
    stroke: #ff5a28;
    stroke-dasharray: 10 6;
  }
  .handle {
    cursor: grab;
    outline: none;
  }
  .reach {
    fill: transparent;
  }
  .dot {
    fill: var(--line, #ffd400);
    stroke: #000;
    stroke-width: 2;
    r: 13px;
  }
  .handle:focus-visible .dot {
    stroke: var(--focus, #00ffff);
    stroke-width: 4;
  }
  text {
    fill: #000;
    font: bold 0.85rem system-ui, sans-serif;
    pointer-events: none;
  }
</style>
