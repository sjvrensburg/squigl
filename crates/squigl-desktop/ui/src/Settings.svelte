<script lang="ts">
  // The settings dialog: colours and their adjustments, the view, the app's look,
  // the reading models, what they are asked, the block finder, and the keyboard.
  // Sliders preview as they move and save when let go; a text or number field
  // saves when it is left or Enter is pressed; every other control saves at once.
  import {
    defaultPrompts,
    dispatch,
    type BackendConfig,
    type Config,
    type DisplayMode,
    type LocalDevice,
    type PromptsConfig,
    type SpeechSlice,
    type Theme,
    type VoiceInfo,
  } from "./lib/engine";
  import { bounded, DEVICES, fresh, kindLabel, KINDS, moved, removed, replaced, type Kind } from "./lib/backends";
  import { MODES } from "./lib/modes";
  import { ACTIONS, keyFor, keyLabel, rebind, type Action } from "./lib/shortcuts";

  let { config, speech, voices: all, open = $bindable(), onnotice }: {
    config: Config;
    speech: SpeechSlice | null;
    voices: VoiceInfo[];
    open: boolean;
    onnotice: (text: string) => void;
  } = $props();

  let dialog: HTMLDialogElement;
  let heading: HTMLHeadingElement;
  // The action waiting for its new key, if any.
  let capturing = $state<Action | null>(null);

  const THEMES: [Theme, string][] = [
    ["dark", "Dark"],
    ["light", "Light"],
    ["high-contrast-yellow", "High contrast, yellow on black"],
    ["high-contrast-white", "High contrast, white on black"],
  ];

  $effect(() => {
    if (open && !dialog.open) {
      dialog.showModal();
      // Focus where the dialog starts, for an OS magnifier following focus.
      heading.focus();
    } else if (!open && dialog.open) {
      dialog.close();
    }
  });

  async function save(next: Config) {
    try {
      await dispatch({ type: "set-config", config: next });
    } catch (e) {
      onnotice(`Could not save the settings: ${e}`);
    }
  }

  function preview(next: Config) {
    dispatch({ type: "preview-config", config: next }).catch(() => {});
  }

  function display<K extends keyof Config["display"]>(key: K, value: Config["display"][K]): Config {
    return { ...config, display: { ...config.display, [key]: value } };
  }

  function magnifier<K extends keyof Config["magnifier"]>(key: K, value: Config["magnifier"][K]): Config {
    return { ...config, magnifier: { ...config.magnifier, [key]: value } };
  }

  function desktop<K extends keyof Config["desktop"]>(key: K, value: Config["desktop"][K]): Config {
    return { ...config, desktop: { ...config.desktop, [key]: value } };
  }

  function spoken<K extends keyof Config["speech"]>(key: K, value: Config["speech"][K]): Config {
    return { ...config, speech: { ...config.speech, [key]: value } };
  }

  // squigl's own voices first, then the system's by language and name (it may
  // offer hundreds).
  const voices = $derived(
    [...all].sort(
      (a, b) =>
        Number(!a.id.startsWith("kokoro:")) - Number(!b.id.startsWith("kokoro:")) ||
        (a.language ?? "").localeCompare(b.language ?? "") ||
        a.name.localeCompare(b.name),
    ),
  );

  function ui<K extends keyof Config["ui"]>(key: K, value: Config["ui"][K]): Config {
    return { ...config, ui: { ...config.ui, [key]: value } };
  }

  function layout<K extends keyof Config["layout"]>(key: K, value: Config["layout"][K]): Config {
    return { ...config, layout: { ...config.layout, [key]: value } };
  }

  // The reading models. One edit is one save: the engine keeps the models an
  // edit leaves alone and rebuilds only the one that changed.
  const backends = (list: BackendConfig[]): Config => ({ ...config, backends: list });

  function edit(index: number, change: Partial<BackendConfig>) {
    const next = { ...config.backends[index], ...change } as BackendConfig;
    save(backends(replaced(config.backends, index, next)));
  }

  function add(kind: Kind) {
    save(backends([...config.backends, fresh(kind)]));
    onnotice(`Added: ${kindLabel(kind)}`);
  }

  function remove(index: number) {
    const name = config.backends[index]?.name ?? "";
    save(backends(removed(config.backends, index)));
    onnotice(`Removed: ${name}`);
  }

  function move(index: number, to: number) {
    const name = config.backends[index]?.name ?? "";
    save(backends(moved(config.backends, index, to)));
    onnotice(`${name}: now number ${to + 1} of ${config.backends.length}`);
  }

  // What "reset" goes back to; asked for once, when the dialog first opens.
  let shipped = $state<PromptsConfig | null>(null);
  $effect(() => {
    if (open && !shipped) defaultPrompts().then((p) => (shipped = p), () => {});
  });

  const PROMPTS: [keyof PromptsConfig, string][] = [
    ["crop", "For a boxed region"],
    ["formula", "For a block found to be a formula"],
    ["page", "For a whole page"],
  ];

  const prompt = (key: keyof PromptsConfig, value: string): Config => ({
    ...config,
    prompts: { ...config.prompts, [key]: value },
  });

  const hex = (c: [number, number, number]) =>
    "#" + c.map((v) => v.toString(16).padStart(2, "0")).join("");
  const rgb = (h: string): [number, number, number] => [
    parseInt(h.slice(1, 3), 16),
    parseInt(h.slice(3, 5), 16),
    parseInt(h.slice(5, 7), 16),
  ];

  function captureKey(e: KeyboardEvent) {
    if (!capturing) return;
    e.preventDefault();
    e.stopPropagation();
    const action = capturing;
    capturing = null;
    if (e.key === "Escape") {
      onnotice("Shortcut unchanged");
      return;
    }
    if (["Shift", "Control", "Alt", "Meta", "Tab"].includes(e.key)) {
      capturing = action;
      return;
    }
    save(desktop("shortcuts", rebind(config.desktop, action, e.key)));
    const label = ACTIONS.find((a) => a.action === action)!.label;
    onnotice(`${label}: ${keyLabel(e.key)}`);
  }
</script>

<dialog
  bind:this={dialog}
  aria-labelledby="settings-title"
  onclose={() => {
    open = false;
    capturing = null;
  }}
  onkeydowncapture={captureKey}
>
  <h2 id="settings-title" tabindex="-1" bind:this={heading}>Settings</h2>

  <fieldset>
    <legend>Colours</legend>
    <label>
      Colours
      <select
        value={config.display.mode}
        onchange={(e) => save(display("mode", e.currentTarget.value as DisplayMode))}
      >
        {#each MODES as [mode, label]}
          <option value={mode}>{label}</option>
        {/each}
      </select>
    </label>
    {#if config.display.mode === "custom"}
      <label>
        Ink (writing)
        <input
          type="color"
          value={hex(config.display.ink)}
          onchange={(e) => save(display("ink", rgb(e.currentTarget.value)))}
        />
      </label>
      <label>
        Paper (background)
        <input
          type="color"
          value={hex(config.display.paper)}
          onchange={(e) => save(display("paper", rgb(e.currentTarget.value)))}
        />
      </label>
    {/if}
    <label>
      Contrast
      <input
        type="range"
        min="0.5"
        max="4"
        step="0.05"
        value={config.display.contrast}
        oninput={(e) => preview(display("contrast", Number(e.currentTarget.value)))}
        onchange={(e) => save(display("contrast", Number(e.currentTarget.value)))}
      />
      <output>{config.display.contrast.toFixed(2)}</output>
    </label>
    <label>
      Brightness
      <input
        type="range"
        min="-0.5"
        max="0.5"
        step="0.01"
        value={config.display.brightness}
        oninput={(e) => preview(display("brightness", Number(e.currentTarget.value)))}
        onchange={(e) => save(display("brightness", Number(e.currentTarget.value)))}
      />
      <output>{config.display.brightness.toFixed(2)}</output>
    </label>
    <label>
      Mid-tones
      <input
        type="range"
        min="0.3"
        max="3"
        step="0.05"
        value={config.display.gamma}
        oninput={(e) => preview(display("gamma", Number(e.currentTarget.value)))}
        onchange={(e) => save(display("gamma", Number(e.currentTarget.value)))}
      />
      <output>{config.display.gamma.toFixed(2)}</output>
    </label>
    <label>
      <input
        type="checkbox"
        checked={config.display.threshold !== null}
        disabled={config.display.mode === "normal" || config.display.mode === "inverted"}
        onchange={(e) => save(display("threshold", e.currentTarget.checked ? 0.5 : null))}
      />
      Only two colours (no greys)
    </label>
    {#if config.display.threshold !== null}
      <label>
        Cut-off
        <input
          type="range"
          min="0.05"
          max="0.95"
          step="0.01"
          value={config.display.threshold}
          oninput={(e) => preview(display("threshold", Number(e.currentTarget.value)))}
          onchange={(e) => save(display("threshold", Number(e.currentTarget.value)))}
        />
        <output>{config.display.threshold.toFixed(2)}</output>
      </label>
    {/if}
  </fieldset>

  <fieldset>
    <legend>View</legend>
    <label>
      <input
        type="checkbox"
        checked={config.magnifier.smooth}
        onchange={(e) => save(magnifier("smooth", e.currentTarget.checked))}
      />
      Smooth edges when magnified
    </label>
    <label>
      <input
        type="checkbox"
        checked={config.magnifier.reading_line}
        onchange={(e) => save(magnifier("reading_line", e.currentTarget.checked))}
      />
      Reading line across the middle
    </label>
    <label>
      <input
        type="checkbox"
        checked={config.rectify.enabled}
        onchange={(e) => save({ ...config, rectify: { ...config.rectify, enabled: e.currentTarget.checked } })}
      />
      Square up a page or screen seen at an angle
    </label>
    <label>
      <input
        type="checkbox"
        checked={config.rectify.gate}
        onchange={(e) => save({ ...config, rectify: { ...config.rectify, gate: e.currentTarget.checked } })}
      />
      Square up only when sure of the angle, and when it is off by two degrees or more
    </label>
    <label>
      Magnification at start
      <input
        type="number"
        min="1"
        max={config.magnifier.max_magnification}
        step="0.5"
        value={config.magnifier.magnification}
        onchange={(e) => save(magnifier("magnification", Number(e.currentTarget.value)))}
      />
    </label>
  </fieldset>

  <fieldset>
    <legend>Appearance</legend>
    <label>
      Theme
      <select
        value={config.desktop.theme}
        onchange={(e) => save(desktop("theme", e.currentTarget.value as Theme))}
      >
        {#each THEMES as [theme, label]}
          <option value={theme}>{label}</option>
        {/each}
      </select>
    </label>
  </fieldset>

  <fieldset>
    <legend>Readings</legend>
    <label>
      Reading text size
      <input
        type="range"
        min="10"
        max="60"
        step="1"
        value={config.ui.reading_size}
        aria-valuetext={`${config.ui.reading_size} points`}
        oninput={(e) => preview(ui("reading_size", Number(e.currentTarget.value)))}
        onchange={(e) => save(ui("reading_size", Number(e.currentTarget.value)))}
      />
      <output>{config.ui.reading_size} pt</output>
    </label>
    <label>
      Sure of a word from
      <input
        type="range"
        min="0.5"
        max="1"
        step="0.01"
        value={config.ui.steady_threshold}
        aria-valuetext={config.ui.steady_threshold.toFixed(2)}
        aria-describedby="sure-note"
        oninput={(e) => preview(ui("steady_threshold", Number(e.currentTarget.value)))}
        onchange={(e) => save(ui("steady_threshold", Number(e.currentTarget.value)))}
      />
      <output>{config.ui.steady_threshold.toFixed(2)}</output>
    </label>
    <label>
      Hesitant about a word below
      <input
        type="range"
        min="0"
        max="0.9"
        step="0.01"
        value={config.ui.wavering_threshold}
        aria-valuetext={config.ui.wavering_threshold.toFixed(2)}
        aria-describedby="sure-note"
        oninput={(e) => preview(ui("wavering_threshold", Number(e.currentTarget.value)))}
        onchange={(e) => save(ui("wavering_threshold", Number(e.currentTarget.value)))}
      />
      <output>{config.ui.wavering_threshold.toFixed(2)}</output>
    </label>
    <p class="note" id="sure-note">
      How likely the model thought a word. Between the two it is marked as wavering.
    </p>
  </fieldset>

  <fieldset>
    <legend>Reading models</legend>
    <p class="note">
      The first is the one in use when squigl starts. Each reads on its own: readings are
      never merged across models.
    </p>
    {#each config.backends as b, i (i)}
      <fieldset class="model">
        <legend>{i + 1}. {b.name} <span class="kind">({kindLabel(b.kind)})</span></legend>
        <label>
          Name
          <input
            type="text"
            value={b.name}
            onchange={(e) => edit(i, { name: e.currentTarget.value })}
          />
        </label>
        {#if b.kind === "open-ai"}
          <label>
            Address
            <input
              type="url"
              value={b.base_url}
              placeholder="https://api.openai.com/v1"
              aria-describedby="address-note-{i}"
              onchange={(e) => edit(i, { base_url: e.currentTarget.value.trim() })}
            />
          </label>
          <p class="note" id="address-note-{i}">Everything before /chat/completions.</p>
          <label>
            Model
            <input
              type="text"
              value={b.model}
              onchange={(e) => edit(i, { model: e.currentTarget.value.trim() })}
            />
          </label>
          <label>
            Key
            <input
              type="password"
              autocomplete="off"
              value={b.api_key ?? ""}
              placeholder="none"
              onchange={(e) => edit(i, { api_key: e.currentTarget.value || null })}
            />
          </label>
          <label>
            Times to ask
            <input
              type="number"
              min="1"
              max="16"
              value={b.samples}
              onchange={(e) => edit(i, { samples: bounded(e.currentTarget.value, 1, 16, b.samples) })}
            />
          </label>
          <label>
            Temperature
            <input
              type="number"
              min="0"
              max="2"
              step="0.05"
              value={b.temperature}
              onchange={(e) =>
                edit(i, { temperature: bounded(e.currentTarget.value, 0, 2, b.temperature, false) })}
            />
          </label>
          <label>
            Longest reading, in tokens
            <input
              type="number"
              min="16"
              max="32768"
              value={b.max_tokens}
              onchange={(e) =>
                edit(i, { max_tokens: bounded(e.currentTarget.value, 16, 32768, b.max_tokens) })}
            />
          </label>
        {:else if b.kind === "hint-api"}
          <label>
            Address
            <input
              type="url"
              value={b.base_url}
              placeholder="http://127.0.0.1:8093"
              onchange={(e) => edit(i, { base_url: e.currentTarget.value.trim() })}
            />
          </label>
          <label>
            Member
            <input
              type="text"
              value={b.member}
              onchange={(e) => edit(i, { member: e.currentTarget.value.trim() })}
            />
          </label>
          <label>
            Times to ask
            <input
              type="number"
              min="1"
              max="16"
              value={b.samples}
              onchange={(e) => edit(i, { samples: bounded(e.currentTarget.value, 1, 16, b.samples) })}
            />
          </label>
        {:else}
          <label>
            Runs on
            <select
              value={b.device}
              onchange={(e) => edit(i, { device: e.currentTarget.value as LocalDevice })}
            >
              {#each DEVICES as [device, label]}
                <option value={device}>{label}</option>
              {/each}
            </select>
          </label>
          <label>
            Longest reading, in tokens
            <input
              type="number"
              min="16"
              max="8192"
              value={b.max_tokens}
              onchange={(e) =>
                edit(i, { max_tokens: bounded(e.currentTarget.value, 16, 8192, b.max_tokens) })}
            />
          </label>
          <label>
            Most picture tokens
            <input
              type="number"
              min="64"
              max="6000"
              value={b.max_image_tokens}
              aria-describedby="image-note-{i}"
              onchange={(e) =>
                edit(i, {
                  max_image_tokens: bounded(e.currentTarget.value, 64, 6000, b.max_image_tokens),
                })}
            />
          </label>
          <p class="note" id="image-note-{i}">
            The picture is made smaller to fit. Above about 2048, a whole page has lost the
            graphics card.
          </p>
        {/if}
        <div class="row">
          <button disabled={i === 0} onclick={() => move(i, i - 1)}>
            Move up<span class="hidden">: {b.name}</span>
          </button>
          <button disabled={i + 1 === config.backends.length} onclick={() => move(i, i + 1)}>
            Move down<span class="hidden">: {b.name}</span>
          </button>
          <button onclick={() => remove(i)}>Remove<span class="hidden">: {b.name}</span></button>
        </div>
      </fieldset>
    {/each}
    <div class="row">
      {#each KINDS as [kind, label]}
        <button onclick={() => add(kind)}>Add: {label}</button>
      {/each}
    </div>
  </fieldset>

  <fieldset>
    <legend>What a model is asked</legend>
    <p class="note">
      Sent by the built-in model and OpenAI-compatible servers; the hint API has its own.
      The ones squigl comes with are those every comparison of models was made with.
    </p>
    {#each PROMPTS as [key, label]}
      <label class="stack">
        {label}
        <textarea
          rows="3"
          value={config.prompts[key]}
          onchange={(e) => save(prompt(key, e.currentTarget.value))}
        ></textarea>
      </label>
      {#if shipped && config.prompts[key] !== shipped[key]}
        <div class="row">
          <button onclick={() => save(prompt(key, shipped![key]))}>
            Reset<span class="hidden">: {label}</span>
          </button>
        </div>
      {/if}
    {/each}
  </fieldset>

  <fieldset>
    <legend>Block finder</legend>
    <label>
      <input
        type="checkbox"
        checked={config.layout.enabled}
        onchange={(e) => save(layout("enabled", e.currentTarget.checked))}
      />
      Find the blocks of a page (PP-DocLayoutV3)
    </label>
    <label>
      Runs on
      <select
        value={config.layout.device}
        onchange={(e) => save(layout("device", e.currentTarget.value as LocalDevice))}
      >
        {#each DEVICES as [device, label]}
          <option value={device}>{label}</option>
        {/each}
      </select>
    </label>
    <label>
      Lowest score to keep a block
      <input
        type="range"
        min="0.1"
        max="0.9"
        step="0.05"
        value={config.layout.threshold}
        aria-valuetext={config.layout.threshold.toFixed(2)}
        aria-describedby="score-note"
        onchange={(e) => save(layout("threshold", Number(e.currentTarget.value)))}
      />
      <output>{config.layout.threshold.toFixed(2)}</output>
    </label>
    <p class="note" id="score-note">
      Handwriting scores lower than the printed pages the finder learnt from; 0.4 suits it.
    </p>
  </fieldset>

  {#if speech?.available}
    <fieldset>
      <legend>Reading aloud</legend>
      <label>
        Voice
        <select
          value={config.speech.voice ?? ""}
          onchange={(e) => save(spoken("voice", e.currentTarget.value || null))}
        >
          <option value="">The best there is (Kokoro once downloaded)</option>
          {#each voices as v}
            <option value={v.id}>{v.name}{v.language ? ` (${v.language})` : ""}</option>
          {/each}
        </select>
      </label>
      <label>
        Speed
        <input
          type="range"
          min="0.5"
          max="2"
          step="0.05"
          value={config.speech.rate}
          aria-valuetext={`${config.speech.rate.toFixed(2)} times normal`}
          oninput={(e) => preview(spoken("rate", Number(e.currentTarget.value)))}
          onchange={(e) => save(spoken("rate", Number(e.currentTarget.value)))}
        />
        <output>{config.speech.rate.toFixed(2)}×</output>
      </label>
      <label>
        <input
          type="checkbox"
          checked={config.speech.speak_new}
          onchange={(e) => save(spoken("speak_new", e.currentTarget.checked))}
        />
        Read each new reading aloud
      </label>
    </fieldset>
  {/if}

  <fieldset>
    <legend>Keyboard</legend>
    <label>
      <input
        type="checkbox"
        checked={config.desktop.single_key_shortcuts}
        onchange={(e) => save(desktop("single_key_shortcuts", e.currentTarget.checked))}
      />
      Single-key shortcuts (Space, R, M…)
    </label>
    <table>
      <thead>
        <tr><th scope="col">Action</th><th scope="col">Key</th><th scope="col"><span class="hidden">Change</span></th></tr>
      </thead>
      <tbody>
        {#each ACTIONS as { action, label }}
          {@const key = keyFor(action, config.desktop)}
          <tr>
            <th scope="row">{label}</th>
            <td>{key ? keyLabel(key) : "none"}</td>
            <td>
              <button onclick={() => (capturing = action)} aria-pressed={capturing === action}>
                {capturing === action ? "Press a key… (Esc: keep)" : "Change"}
              </button>
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
    <button onclick={() => save(desktop("shortcuts", {}))}>Restore the default keys</button>
  </fieldset>

  <form method="dialog">
    <button>Close</button>
  </form>
</dialog>

<style>
  dialog {
    max-width: min(46rem, 95vw);
    max-height: 90vh;
    background: var(--panel);
    color: var(--text);
    border: 0.15rem solid var(--edge);
    border-radius: 0.5rem;
    padding: 1rem 1.5rem;
  }
  dialog::backdrop {
    background: rgb(0 0 0 / 0.6);
  }
  h2 {
    margin-top: 0;
  }
  fieldset {
    display: grid;
    gap: 0.6rem;
    margin: 0 0 1rem;
    border: 0.1rem solid var(--edge);
    border-radius: 0.35rem;
  }
  legend {
    font-weight: bold;
  }
  label {
    display: flex;
    gap: 0.6rem;
    align-items: center;
    flex-wrap: wrap;
  }
  input[type="range"] {
    flex: 1;
    min-width: 10rem;
  }
  table {
    border-collapse: collapse;
  }
  th,
  td {
    text-align: left;
    padding: 0.2rem 0.75rem 0.2rem 0;
  }
  .model {
    margin: 0;
  }
  button:disabled {
    opacity: 0.5;
  }
  .kind {
    font-weight: normal;
  }
  .row {
    display: flex;
    gap: 0.6rem;
    flex-wrap: wrap;
  }
  .stack {
    flex-direction: column;
    align-items: stretch;
    gap: 0.3rem;
  }
  input[type="text"],
  input[type="url"],
  input[type="password"] {
    flex: 1;
    min-width: 12rem;
  }
  input[type="number"] {
    width: 7rem;
  }
  input[type="text"],
  input[type="url"],
  input[type="password"],
  input[type="number"],
  textarea {
    font: inherit;
    color: var(--text);
    background: var(--bg);
    border: 0.1rem solid var(--edge);
    border-radius: 0.3rem;
    padding: 0.3rem 0.5rem;
  }
  textarea {
    resize: vertical;
  }
  .note {
    margin: 0;
    max-width: 38rem;
  }
  .hidden {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
  }
</style>
