<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from '../lib/Icon.svelte';
  import { strings } from '../lib/strings';

  interface Props {
    open: boolean;
    title: string;
    /** Secondary line under the title, as in the desktop design. */
    hint?: string;
    onClose: () => void;
    children: Snippet;
    footer?: Snippet;
  }

  const { open, title, hint = '', onClose, children, footer }: Props = $props();
</script>

{#if open}
  <div class="scrim" role="presentation" onclick={onClose}></div>
  <div class="dialog" role="dialog" aria-modal="true" aria-label={title}>
    <header class="head">
      <div class="titles">
        <h2>{title}</h2>
        {#if hint}<p>{hint}</p>{/if}
      </div>
      <button class="close" onclick={onClose} aria-label={strings.close}><Icon name="x" size={16} /></button>
    </header>
    <div class="body">
      {@render children()}
    </div>
    {#if footer}
      <footer class="foot">{@render footer()}</footer>
    {/if}
  </div>
{/if}

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 90;
    background: rgba(11, 18, 32, 0.45);
  }

  .dialog {
    position: fixed;
    top: 50%;
    left: 50%;
    z-index: 91;
    display: flex;
    flex-direction: column;
    width: min(620px, calc(100vw - 64px));
    max-height: min(760px, calc(100vh - 96px));
    border: 1px solid var(--border);
    border-radius: 14px;
    background: var(--bg);
    box-shadow: 0 24px 64px rgba(11, 18, 32, 0.28);
    transform: translate(-50%, -50%);
    overflow: hidden;
  }

  .head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 16px;
    padding: 20px 20px 16px;
    border-bottom: 1px solid var(--hairline);
  }

  .titles h2 {
    margin: 0;
    font-size: 16px;
    font-weight: 600;
    color: var(--ink);
  }

  .titles p {
    margin: 6px 0 0;
    font-size: 12px;
    color: var(--muted-2);
  }

  .close {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 28px;
    border-radius: 8px;
    color: var(--muted);
  }

  .close:hover {
    background: var(--hover);
    color: var(--ink);
  }

  .body {
    flex: 1 1 auto;
    overflow: auto;
    padding: 18px 20px 4px;
  }

  .foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 16px 20px;
    border-top: 1px solid var(--hairline);
  }
</style>
