<script lang="ts">
  import Icon from '../lib/Icon.svelte';
  import { isTauri } from '../lib/engine-select';
  import { strings } from '../lib/strings';

  interface Props {
    /** Document name shown next to the brand in the reader. */
    docName?: string;
    /** Optional settings action for the desktop home screen. */
    onsettings?: () => void;
  }

  const { docName = '', onsettings }: Props = $props();

  /** Window controls for the custom title bar (desktop windows have no decorations). */
  async function windowAction(action: 'minimize' | 'maximize' | 'close'): Promise<void> {
    if (!isTauri()) return;
    const { getCurrentWindow } = await import('@tauri-apps/api/window');
    const current = getCurrentWindow();
    if (action === 'minimize') await current.minimize();
    else if (action === 'maximize') await current.toggleMaximize();
    else await current.close();
  }
</script>

<header class="titlebar" data-tauri-drag-region>
  <div class="tb-left" data-tauri-drag-region>
    <span class="tb-logo" data-tauri-drag-region><Icon name="file" size={13} /></span>
    <span class="tb-brand" data-tauri-drag-region>{strings.appName}</span>
    {#if docName}
      <span class="tb-sep" data-tauri-drag-region>|</span>
      <span class="tb-doc" data-tauri-drag-region title={docName}>{docName}</span>
    {/if}
  </div>
  <span class="tb-grow" data-tauri-drag-region></span>
  {#if onsettings}
    <button class="tb-settings" onclick={onsettings} aria-label={strings.settings}>
      <Icon name="settings" size={18} />
    </button>
  {/if}
  {#if isTauri()}
    <div class="win-group">
      <button class="win" onclick={() => void windowAction('minimize')} aria-label={strings.minimize}>
        <Icon name="minus" size={14} />
      </button>
      <button class="win" onclick={() => void windowAction('maximize')} aria-label={strings.maximize}>
        <Icon name="expand" size={12} />
      </button>
      <button class="win close" onclick={() => void windowAction('close')} aria-label={strings.close}>
        <Icon name="x" size={14} />
      </button>
    </div>
  {/if}
</header>

<style>
  .titlebar {
    display: flex;
    flex: none;
    align-items: center;
    height: 40px;
    padding: 0 0 0 14px;
    gap: 10px;
    background: var(--bar);
    border-bottom: 1px solid var(--hairline);
    user-select: none;
  }

  .tb-left {
    display: flex;
    align-items: center;
    gap: 9px;
    height: 40px;
    min-width: 0;
  }

  .tb-logo {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 22px;
    height: 22px;
    border-radius: 6px;
    background: var(--brand);
    color: #fff;
  }

  .tb-brand {
    font-size: 12px;
    font-weight: 600;
    color: var(--ink);
  }

  .tb-sep {
    font-size: 11px;
    color: #c9ced8;
  }

  .tb-doc {
    overflow: hidden;
    max-width: 40%;
    font-size: 12px;
    color: var(--muted);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .tb-grow {
    flex: 1 1 auto;
  }

  .tb-settings {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 34px;
    height: 34px;
    margin-right: 6px;
    border-radius: 8px;
    color: var(--muted);
  }

  .tb-settings:hover {
    background: var(--surface-2);
    color: var(--ink);
  }

  .win-group {
    display: flex;
    align-items: center;
  }

  .win {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 44px;
    height: 44px;
    border-radius: 8px;
    color: var(--muted);
  }

  .win:hover {
    background: var(--surface-2);
    color: var(--ink);
  }

  .win.close:hover {
    background: #e5484d;
    color: #fff;
  }
</style>
