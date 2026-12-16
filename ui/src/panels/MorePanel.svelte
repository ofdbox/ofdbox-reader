<script lang="ts">
  import Icon from '../lib/Icon.svelte';
  import { strings } from '../lib/strings';
  import type { MoreAction } from '../lib/more-actions';

  interface Props {
    page: number;
    count: number;
    zoom: number;
    night: boolean;
    onAction: (action: MoreAction) => void;
  }

  const { page, count, zoom, night, onAction }: Props = $props();

  const actions: { id: MoreAction; label: string; icon: string }[] = $derived([
    { id: 'outline', label: strings.outline, icon: 'list' },
    { id: 'attachments', label: strings.attachments, icon: 'file' },
    { id: 'thumbs', label: strings.thumbnails, icon: 'grid' },
    { id: 'search', label: strings.search, icon: 'search' },
    { id: 'bookmark', label: strings.bookmarks, icon: 'bookmark' },
    { id: 'theme', label: night ? strings.day : strings.night, icon: night ? 'sun' : 'moon' },
    { id: 'share', label: strings.share, icon: 'share' },
    { id: 'export', label: strings.export, icon: 'download' },
    { id: 'settings', label: strings.settings, icon: 'settings' }
  ]);

  const progress = $derived(count > 0 ? Math.min(1, Math.max(0, page / count)) : 0);
</script>

<div class="title-row">
  <span class="title">第 {page} / {count} 页</span>
  <span class="zoom">{Math.round(zoom * 100)}%</span>
</div>

<div class="progress">
  <span class="track"><span class="fill" style="width:{progress * 100}%"></span></span>
</div>

<div class="grid">
  {#each actions as action (action.id)}
    <button class="action" onclick={() => onAction(action.id)}>
      <span class="badge"><Icon name={action.icon} size={21} /></span>
      <span class="label">{action.label}</span>
    </button>
  {/each}
</div>

<style>
  .title-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex: none;
    height: 30px;
    padding: 0 20px;
  }

  .title {
    font-size: 12px;
    font-weight: 600;
    color: var(--ink);
  }

  .zoom {
    font-family: 'Inter', var(--font-ui);
    font-size: 11px;
    color: var(--muted-2);
  }

  .progress {
    display: flex;
    align-items: center;
    flex: none;
    height: 22px;
    padding: 0 20px;
  }

  .track {
    flex: 1 1 auto;
    height: 4px;
    overflow: hidden;
    border-radius: var(--r-pill);
    background: var(--track-2);
  }

  .fill {
    display: block;
    height: 100%;
    border-radius: var(--r-pill);
    background: var(--brand);
  }

  .grid {
    display: grid;
    grid-template-columns: repeat(4, 1fr);
    gap: 18px 0;
    padding: 16px 16px calc(14px + var(--inset-bottom));
  }

  .action {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 7px;
  }

  .badge {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 46px;
    height: 46px;
    border-radius: 23px;
    background: var(--surface-2);
    color: var(--muted);
  }

  .action:active .badge {
    background: var(--brand-soft);
    color: var(--brand);
  }

  .label {
    font-size: 10.5px;
    color: var(--muted);
  }
</style>
