<script lang="ts">
  import type { Snippet } from 'svelte';

  interface Props {
    open: boolean;
    onClose: () => void;
    /** Full height instead of the design's content-sized sheet. */
    full?: boolean;
    children: Snippet;
  }

  const { open, onClose, full = false, children }: Props = $props();
</script>

{#if open}
  <div class="scrim" role="presentation" onclick={onClose}></div>
  <section class="sheet" class:full aria-modal="true" role="dialog">
    <div class="grip-row"><span class="grip"></span></div>
    {@render children()}
  </section>
{/if}

<style>
  .scrim {
    position: absolute;
    inset: 0;
    z-index: 40;
    background: var(--scrim);
    animation: fade 160ms ease both;
  }

  .sheet {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    z-index: 50;
    display: flex;
    flex-direction: column;
    max-height: 88%;
    padding-bottom: var(--inset-bottom);
    overflow: hidden;
    background: var(--bg);
    border-radius: var(--r-sheet) var(--r-sheet) 0 0;
    box-shadow: var(--shadow-sheet);
    animation: rise 220ms cubic-bezier(0.22, 0.9, 0.28, 1) both;
  }

  .sheet.full {
    top: 0;
    max-height: none;
    border-radius: 0;
  }

  .grip-row {
    display: flex;
    align-items: center;
    justify-content: center;
    flex: none;
    height: 22px;
    padding-top: 2px;
  }

  .grip {
    width: 40px;
    height: 4px;
    border-radius: var(--r-pill);
    background: #d7dce4;
  }

  @keyframes rise {
    from {
      transform: translateY(12%);
      opacity: 0.6;
    }
    to {
      transform: translateY(0);
      opacity: 1;
    }
  }

  @keyframes fade {
    from {
      opacity: 0;
    }
    to {
      opacity: 1;
    }
  }
</style>
