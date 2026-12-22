<script lang="ts">
  import Icon from '../lib/Icon.svelte';
  import { strings } from '../lib/strings';

  interface Props {
    page: number;
    count: number;
    zoom: number;
    onPrev: () => void;
    onNext: () => void;
    onZoomOut: () => void;
    onZoomIn: () => void;
    /** Mobile: opens the browse drawer (thumbnails, outline, bookmarks). */
    onOpenDrawer?: () => void;
  }

  const { page, count, zoom, onPrev, onNext, onZoomOut, onZoomIn, onOpenDrawer }: Props =
    $props();
</script>

<div class="pill">
  {#if onOpenDrawer}
    <button class="step browse" onclick={onOpenDrawer} aria-label={strings.browse} title={strings.browse}>
      <Icon name="panel-left" size={16} />
    </button>
  {/if}
  <button class="step" onclick={onPrev} aria-label={strings.previousPage} disabled={page <= 1}>
    <Icon name="chevron-left" size={16} />
  </button>
  <span class="label page">{page} / {count}</span>
  <button class="step" onclick={onNext} aria-label={strings.nextPage} disabled={page >= count}>
    <Icon name="chevron-right" size={16} />
  </button>

  <span class="divider" aria-hidden="true"></span>

  <button class="step small" onclick={onZoomOut} aria-label={strings.zoomOut}>
    <Icon name="minus" size={15} />
  </button>
  <span class="label zoom">{Math.round(zoom * 100)}%</span>
  <button class="step small" onclick={onZoomIn} aria-label={strings.zoomIn}>
    <Icon name="plus" size={15} />
  </button>
</div>

<style>
  .pill {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 4px;
    height: 46px;
    padding: 0 8px;
    border-radius: var(--r-pill);
    background: var(--bg);
    box-shadow: var(--shadow-pill);
  }

  .step {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 30px;
    height: 30px;
    border-radius: 8px;
    color: var(--muted);
  }

  .step.small {
    width: 28px;
    height: 28px;
  }

  .step:disabled {
    opacity: 0.35;
    cursor: default;
  }

  .step:not(:disabled):hover {
    background: var(--surface-2);
  }

  .step.browse {
    background: var(--brand-soft);
    color: var(--brand);
  }

  .step.browse:hover {
    background: var(--brand-soft-2);
  }

  .label {
    font-family: 'Inter', var(--font-ui);
    font-size: 11px;
    font-weight: 500;
    line-height: 1.4;
    text-align: center;
    color: var(--ink);
    font-variant-numeric: tabular-nums;
  }

  .label.page {
    width: 72px;
  }

  .label.zoom {
    width: 42px;
  }

  .divider {
    width: 1px;
    height: 20px;
    background: var(--hairline);
  }
</style>
