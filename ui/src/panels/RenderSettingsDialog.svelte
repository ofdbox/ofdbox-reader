<script lang="ts">
  import { onMount } from 'svelte';
  import Icon from '../lib/Icon.svelte';
  import { isTauri } from '../lib/engine-select';
  import { app, reader, setRenderBackendPreference, setShellPreference, setTheme, settings, showToast } from '../lib/state.svelte';
  import type { CompressionLevel, RenderBackend } from '../lib/state.svelte';
  import { LANGUAGE_OPTIONS, i18n, setLocalePreference, strings } from '../lib/strings';
  import type { LocalePreference } from '../lib/strings';
  import type { ReaderPort } from '../lib/port';

  interface Props {
    port: ReaderPort;
    onClose: () => void;
  }

  const { port, onClose }: Props = $props();

  function onLanguageChange(event: Event): void {
    setLocalePreference((event.currentTarget as HTMLSelectElement).value as LocalePreference);
  }

  const levels = $derived<{ id: CompressionLevel; name: string; hint: string }[]>([
    { id: 'off', name: strings.compressionOff, hint: strings.compressionOffHint },
    { id: 'safe', name: strings.compressionSafe, hint: strings.compressionSafeHint },
    { id: 'balanced', name: strings.compressionBalanced, hint: strings.compressionBalancedHint },
    { id: 'aggressive', name: strings.compressionAggressive, hint: strings.compressionAggressiveHint }
  ]);

  const backends = $derived<{ id: RenderBackend; name: string; icon: 'expand' | 'grid' }[]>([
    { id: 'gpu', name: strings.backendGpu, icon: 'expand' },
    { id: 'cpu', name: strings.backendCpu, icon: 'grid' }
  ]);

  let compression = $state<CompressionLevel>(settings.compression);
  let backend = $state<RenderBackend>(settings.backend);
  let theme = $state<'light' | 'dark'>(app.theme);

  // The engine is the source of truth: it may be running a different preset than the last visit.
  onMount(() => {
    void port
      .renderOptions?.()
      .then((current) => {
        compression = current.compact;
        backend = current.backend;
        settings.compression = current.compact;
        setRenderBackendPreference(current.backend);
      })
      .catch(() => {
        /* keep the stored values */
      });
  });

  function save(): void {
    settings.compression = compression;
    if (theme !== app.theme) setTheme(theme);
    onClose();
    if (!port.setRenderOptions) {
      showToast(strings.renderUnsupported);
      return;
    }
    void port
      .setRenderOptions({ compact: compression, backend })
      .then((applied) => {
        settings.compression = applied.compact;
        setRenderBackendPreference(applied.backend);
        if (applied.backend !== backend) {
          showToast(strings.renderCpuOnly);
        }
        // Compaction changes the scene: reload the tiles already on screen.
        reader.reloadToken += 1;
      })
      .catch((error: unknown) => {
        showToast(error instanceof Error ? error.message : strings.renderApplyFailed);
      });
  }

  function restore(): void {
    compression = 'safe';
    backend = 'gpu';
    theme = app.theme;
  }
</script>

<section class="group">
  <h3>{strings.compressionTitle}</h3>
  <div class="cards">
    {#each levels as level (level.id)}
      <button class="card" class:on={compression === level.id} onclick={() => (compression = level.id)}>
        <span class="radio" class:on={compression === level.id}></span>
        <span class="text">
          <span class="name">{level.name}</span>
          <span class="hint">{level.hint}</span>
        </span>
      </button>
    {/each}
  </div>
</section>

<section class="group">
  <h3>{strings.renderBackend}</h3>
  <div class="seg">
    {#each backends as option (option.id)}
      <button class="seg-item" class:on={backend === option.id} onclick={() => (backend = option.id)}>
        <Icon name={option.icon} size={15} />
        {option.name}
      </button>
    {/each}
  </div>
</section>

<section class="group">
  <h3>{strings.interfaceTheme}</h3>
  <div class="seg">
    <button class="seg-item" class:on={theme === 'light'} onclick={() => (theme = 'light')}>
      <Icon name="sun" size={15} />{strings.themeLight}
    </button>
    <button class="seg-item" class:on={theme === 'dark'} onclick={() => (theme = 'dark')}>
      <Icon name="moon" size={15} />{strings.themeDark}
    </button>
  </div>
</section>

<section class="group">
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
</section>

{#if !isTauri()}
  <section class="group">
    <h3>{strings.interfaceMode}</h3>
    <div class="seg">
      <button
        class="seg-item"
        class:on={app.shellPreference === 'auto'}
        onclick={() => setShellPreference('auto')}
      >
        {strings.interfaceAuto}
      </button>
      <button
        class="seg-item"
        class:on={app.shellPreference === 'desktop'}
        onclick={() => setShellPreference('desktop')}
      >
        {strings.interfaceDesktop}
      </button>
      <button
        class="seg-item"
        class:on={app.shellPreference === 'mobile'}
        onclick={() => setShellPreference('mobile')}
      >
        {strings.interfaceMobile}
      </button>
    </div>
    <p class="note">{strings.interfaceModeNote}</p>
  </section>
{/if}

<p class="note">{strings.renderSettingsNote}</p>

<div class="actions">
  <button class="ghost" onclick={restore}>
    <Icon name="clock" size={14} />{strings.resetDefaults}
  </button>
  <div class="right">
    <button class="secondary" onclick={onClose}>{strings.cancel}</button>
    <button class="primary" onclick={save}>{strings.saveRerender}</button>
  </div>
</div>

<style>
  .group {
    padding: 6px 0 18px;
  }

  .group + .group {
    border-top: 1px solid var(--hairline);
    padding-top: 18px;
  }

  h3 {
    margin: 0 0 12px;
    font-size: 12px;
    font-weight: 500;
    color: var(--muted-2);
  }

  .cards {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .card {
    display: flex;
    align-items: center;
    gap: 12px;
    width: 100%;
    padding: 12px 14px;
    border: 1px solid var(--border);
    border-radius: 10px;
    text-align: left;
  }

  .card:hover {
    border-color: var(--border-2);
  }

  .card.on {
    border-color: var(--brand-border);
    background: var(--brand-soft);
  }

  .radio {
    position: relative;
    width: 16px;
    height: 16px;
    border: 1.5px solid var(--border-2);
    border-radius: 50%;
    flex: none;
  }

  .radio.on {
    border-color: var(--brand);
  }

  .radio.on::after {
    content: '';
    position: absolute;
    inset: 3px;
    border-radius: 50%;
    background: var(--brand);
  }

  .text {
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .name {
    font-size: 13px;
    font-weight: 600;
    color: var(--ink);
  }

  .hint {
    font-size: 11px;
    color: var(--muted-2);
  }

  .seg {
    display: flex;
    gap: 8px;
    padding: 4px;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--surface-2);
  }

  .seg-item {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 7px;
    flex: 1 1 0;
    height: 38px;
    border-radius: 8px;
    font-size: 12px;
    color: var(--muted);
  }

  .seg-item.on {
    background: var(--bg);
    color: var(--ink);
    font-weight: 600;
    box-shadow: 0 1px 3px rgba(15, 23, 42, 0.12);
  }

  .lang-select {
    width: 100%;
    height: 38px;
    padding: 0 10px;
    border: 0;
    border-radius: 8px;
    background: var(--bg);
    color: var(--ink);
    font: inherit;
    font-size: 12px;
    box-shadow: 0 1px 3px rgba(15, 23, 42, 0.12);
  }

  .note {
    margin: 0 0 6px;
    font-size: 11px;
    line-height: 1.5;
    color: var(--muted-2);
  }

  .actions {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    width: auto;
    margin: 4px -20px -4px;
    padding: 14px 20px;
    border-top: 1px solid var(--hairline);
  }

  .right {
    display: flex;
    gap: 8px;
  }

  .ghost {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 36px;
    padding: 0 10px;
    border-radius: 9px;
    font-size: 12px;
    color: var(--muted);
  }

  .ghost:hover {
    background: var(--hover);
    color: var(--ink);
  }

  .secondary {
    height: 36px;
    padding: 0 16px;
    border: 1px solid var(--border-2);
    border-radius: 9px;
    font-size: 13px;
    color: var(--ink);
  }

  .secondary:hover {
    background: var(--hover);
  }

  .primary {
    height: 36px;
    padding: 0 18px;
    border-radius: 9px;
    background: var(--brand);
    font-size: 13px;
    font-weight: 600;
    color: #fff;
  }

  .primary:hover {
    filter: brightness(1.06);
  }
</style>
