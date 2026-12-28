<script lang="ts">
  import Icon from '../lib/Icon.svelte';
  import { strings } from '../lib/strings';

  interface Props {
    title: string;
    onBack: () => void;
    onSearch?: () => void;
    onPresent?: () => void;
    onMore?: () => void;
  }

  const { title, onBack, onSearch, onPresent, onMore }: Props = $props();
</script>

<header class="topbar">
  <button class="icon-btn" onclick={onBack} aria-label={strings.back}>
    <Icon name="chevron-left" />
  </button>
  <div class="title" title={title}>{title}</div>
  {#if onSearch}
    <button class="icon-btn" onclick={() => onSearch?.()} aria-label={strings.search}>
      <Icon name="search" />
    </button>
  {/if}
  {#if onPresent}
    <button class="icon-btn" onclick={() => onPresent?.()} aria-label={strings.present}>
      <Icon name="play" />
    </button>
  {/if}
  {#if onMore}
    <button class="icon-btn" onclick={() => onMore?.()} aria-label={strings.more}>
      <Icon name="more" />
    </button>
  {/if}
</header>

<style>
  .topbar {
    display: flex;
    align-items: center;
    gap: 4px;
    flex: none;
    height: calc(52px + var(--inset-top));
    padding: var(--inset-top) 10px 0;
    background: var(--bg);
  }

  .title {
    flex: 1 1 auto;
    min-width: 0;
    overflow: hidden;
    font-size: 13px;
    font-weight: 600;
    line-height: 1.4;
    text-align: center;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--ink);
  }
</style>
