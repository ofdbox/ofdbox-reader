<script lang="ts">
  import { onMount } from 'svelte';
  import {
    app,
    reader,
    setRenderBackendPreference,
    setShellPreference,
    setTheme,
    settings,
    showToast
  } from '../lib/state.svelte';
  import type { RenderBackend } from '../lib/state.svelte';
  import { isTauri } from '../lib/engine-select';
  import { LANGUAGE_OPTIONS, i18n, setLocalePreference, strings } from '../lib/strings';
  import type { LocalePreference } from '../lib/strings';
  import { setTileMode, tileMode } from '../lib/tile-mode';
  import type { ReaderPort } from '../lib/port';
  import { version as appVersion } from '../../package.json';

  interface Props {
    port: ReaderPort;
  }

  const { port }: Props = $props();
  const canSwitchBackend = $derived.by(
    () =>
      port.kind === 'native' &&
      port.renderOptions !== undefined &&
      port.setRenderOptions !== undefined
  );

  let backend = $state<RenderBackend>(settings.backend);
  let backendBusy = $state(false);

  /** Settings are UI-only until the engine port exposes cache options. */
  let memory = $state<'low' | 'balanced' | 'fast'>('balanced');

  onMount(() => {
    if (port.kind !== 'native' || !port.renderOptions) return;
    void port.renderOptions()
      .then((current) => {
        backend = current.backend;
        setRenderBackendPreference(current.backend);
      })
      .catch(() => {
        /* keep the stored value */
      });
  });

  async function chooseBackend(next: RenderBackend): Promise<void> {
    if (!port.renderOptions || !port.setRenderOptions || backendBusy || next === backend) return;
    backendBusy = true;
    try {
      const current = await port.renderOptions().catch(() => ({
        compact: settings.compression,
        backend
      }));
      const applied = await port.setRenderOptions({ compact: current.compact, backend: next });
      backend = applied.backend;
      setRenderBackendPreference(applied.backend);
      if (applied.backend !== next) showToast(strings.renderCpuOnly);
      reader.reloadToken += 1;
    } catch (error) {
      showToast(error instanceof Error ? error.message : strings.renderApplyFailed);
    } finally {
      backendBusy = false;
    }
  }

  function onLanguageChange(event: Event): void {
    setLocalePreference((event.currentTarget as HTMLSelectElement).value as LocalePreference);
  }
</script>

<div class="body">

  <h3>{strings.tileRendering}</h3>
  <div class="seg">
    <button class:active={$tileMode === 'img'} onclick={() => setTileMode('img')}>{strings.tileImage}</button>
    <button class:active={$tileMode === 'canvas'} onclick={() => setTileMode('canvas')}>{strings.tileCanvas}</button>
  </div>
  <p class="note">{strings.tileRenderingNote}</p>
  <h3>{strings.readingMode}</h3>
  <div class="seg">
    <button class:active={reader.continuous} onclick={() => (reader.continuous = true)}>
      {strings.continuousScroll}
    </button>
    <button class:active={!reader.continuous} onclick={() => (reader.continuous = false)}>
      {strings.singlePage}
    </button>
  </div>
  <p class="note">{strings.readingModeNote}</p>

  {#if canSwitchBackend}
    <h3>{strings.renderBackend}</h3>
    <div class="seg">
      <button
        class:active={backend === 'gpu'}
        disabled={backendBusy}
        onclick={() => void chooseBackend('gpu')}
      >
        {strings.backendGpu}
      </button>
      <button
        class:active={backend === 'cpu'}
        disabled={backendBusy}
        onclick={() => void chooseBackend('cpu')}
      >
        {strings.backendCpu}
      </button>
    </div>
    <p class="note">{strings.renderBackendHint}</p>
  {/if}

  <h3>{strings.theme}</h3>
  <div class="seg">
    <button class:active={app.theme === 'light'} onclick={() => setTheme('light')}>
      {strings.themeLight}
    </button>
    <button class:active={app.theme === 'dark'} onclick={() => setTheme('dark')}>
      {strings.themeDark}
    </button>
  </div>

  <h3>{strings.language}</h3>
  <div class="seg">
    <select
      class="lang-select"
      aria-label={strings.language}
      value={i18n.preference}
      onchange={onLanguageChange}
    >
      <option value="system">{strings.languageSystem}</option>
      {#each LANGUAGE_OPTIONS as option (option.value)}
        <option value={option.value}>{option.label}</option>
      {/each}
    </select>
  </div>
  <p class="note">{strings.languageNote}</p>

  {#if !isTauri()}
    <h3>{strings.interfaceMode}</h3>
    <div class="seg">
      <button class:active={app.shellPreference === 'auto'} onclick={() => setShellPreference('auto')}>
        {strings.interfaceAuto}
      </button>
      <button
        class:active={app.shellPreference === 'desktop'}
        onclick={() => setShellPreference('desktop')}
      >
        {strings.interfaceDesktop}
      </button>
      <button
        class:active={app.shellPreference === 'mobile'}
        onclick={() => setShellPreference('mobile')}
      >
        {strings.interfaceMobile}
      </button>
    </div>
    <p class="note">{strings.interfaceModeNote}</p>
  {/if}

  <h3>{strings.memory}</h3>
  <div class="seg">
    <button class:active={memory === 'low'} onclick={() => (memory = 'low')}>{strings.memoryLow}</button>
    <button class:active={memory === 'balanced'} onclick={() => (memory = 'balanced')}>
      {strings.memoryBalanced}
    </button>
    <button class:active={memory === 'fast'} onclick={() => (memory = 'fast')}>{strings.memoryFast}</button>
  </div>
  <p class="note">{strings.memoryNote}</p>

  <h3>{strings.engine}</h3>
  <p class="row">{strings.engineMock}</p>
  <p class="note">{strings.engineNote}</p>

  <h3>{strings.about}</h3>
  <p class="row">{strings.appName} · {appVersion}</p>
  <p class="note">{strings.aboutNote}</p>
</div>

<style>
  .body {
    flex: 1 1 auto;
    overflow: auto;
    padding: 4px 20px calc(20px + var(--inset-bottom));
  }

  h3 {
    margin: 16px 0 8px;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.02em;
    text-transform: none;
    color: var(--muted-2);
  }

  .seg {
    display: flex;
    gap: 4px;
    padding: 4px;
    border-radius: var(--r-card);
    background: var(--surface-2);
  }

  .seg button {
    flex: 1 1 0;
    height: 30px;
    border-radius: 8px;
    font-size: 12px;
    color: var(--muted);
  }

  .seg button.active {
    background: var(--bg);
    color: var(--ink);
    font-weight: 600;
    box-shadow: 0 1px 2px rgba(11, 18, 32, 0.08);
  }

  .seg button:disabled {
    opacity: 0.55;
  }

  .lang-select {
    width: 100%;
    height: 30px;
    padding: 0 8px;
    border: 0;
    border-radius: 8px;
    background: var(--bg);
    color: var(--ink);
    font: inherit;
    font-size: 12px;
    box-shadow: 0 1px 2px rgba(11, 18, 32, 0.08);
  }

  .row {
    margin: 0;
    padding: 12px 0;
    font-size: 12.5px;
    color: var(--ink);
    border-bottom: 1px solid var(--hairline);
  }

  .note {
    margin: 8px 0 0;
    font-size: 10.5px;
    line-height: 1.5;
    color: var(--muted-2);
  }
</style>
