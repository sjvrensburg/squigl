<script lang="ts">
  // The bar that says where squaring up is, with what can be done about it: get
  // the model, look again, set the corners by hand.
  import type { Command } from "./lib/engine";
  import type { ModelStatus } from "./lib/reading";
  import { size } from "./lib/reading";
  import { statusText, type RectifySlice } from "./lib/squareup";

  let {
    rectify,
    model,
    usable,
    again,
    run,
    onuse,
  }: {
    rectify: RectifySlice;
    /** The page geometry model, when this build has one. */
    model: ModelStatus | null;
    /** Whether the corners being set can be used. */
    usable: boolean;
    /** The key that looks again, for its button. */
    again: string;
    run: (command: Command) => void;
    /** Use the corners being set. */
    onuse: () => void;
  } = $props();

  const kind = $derived(rectify.state.kind);
  const phase = $derived(model?.phase ?? null);
</script>

<div class="square-up" role="group" aria-label="Square up">
  <span role="status" aria-live="polite">
    {statusText(rectify.state, model, rectify.corners === null && rectify.suggested !== null)}
  </span>
  {#if kind === "editing"}
    <button class="primary" disabled={!usable} onclick={onuse}>Use these corners</button>
    <button onclick={() => run({ type: "edit-corners", on: false })}>Cancel</button>
    {#if !usable}
      <span class="hint">The corners must go round the page in order, without crossing.</span>
    {/if}
  {:else}
    {#if kind === "needs-model" && model && phase}
      {#if phase.phase === "downloading"}
        <progress value={phase.done} max={phase.total}></progress>
        <button onclick={() => run({ type: "cancel-model-download", name: model.name })}>Stop the download</button>
      {:else if phase.phase === "not-installed"}
        <button class="primary" onclick={() => run({ type: "prepare-model", name: model.name })}>
          Download it ({size(phase.size)})
        </button>
      {:else if phase.phase === "installed" || phase.phase === "failed"}
        <button onclick={() => run({ type: "prepare-model", name: model.name })}>Get it ready</button>
      {/if}
    {/if}
    {#if kind === "locked" || kind === "failed" || kind === "calibrating"}
      <button onclick={() => run({ type: "recalibrate" })}>Look again <kbd>{again}</kbd></button>
    {/if}
    <button onclick={() => run({ type: "edit-corners", on: true })}>
      {kind === "corners" ? "Move the corners" : "Set the corners by hand"}
    </button>
    {#if kind === "corners"}
      <button onclick={() => run({ type: "set-corners", corners: null })}>
        {model ? "Work it out again" : "Forget the corners"}
      </button>
    {/if}
  {/if}
</div>

<style>
  .square-up {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem 0.75rem;
    align-items: center;
    padding: 0.4rem 0.75rem;
    background: var(--panel);
    border-top: 0.1rem solid var(--edge);
  }
  .primary {
    border-color: var(--text);
    font-weight: 600;
  }
  .hint {
    opacity: 0.85;
  }
  progress {
    width: 10rem;
  }
</style>
