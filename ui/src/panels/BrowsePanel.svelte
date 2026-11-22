<script lang="ts">
  import Icon from '../lib/Icon.svelte';
  import Thumb from '../components/Thumb.svelte';
  import { app, reader } from '../lib/state.svelte';
  import type { BrowseTab } from '../lib/state.svelte';
  import { strings } from '../lib/strings';
  import type { OutlineItem, ReaderPort } from '../lib/port';

  interface Props {
    port: ReaderPort;
    current: number;
    onPick: (page: number) => void;
  }

  const { port, current, onPick }: Props = $props();

  const doc = $derived(reader.doc);
  const pages = $derived(doc ? Array.from({ length: doc.pageCount }, (_, index) => index) : []);

  let outline = $state<OutlineItem[]>([]);

  $effect(() => {
    let alive = true;
    port
      .outline()
      .then((items) => {
        if (alive) outline = items;
      })
      .catch(() => {
        outline = [];
      });
    return () => {
      alive = false;
    };
  });

  const tabs: { id: BrowseTab; label: string }[] = [
    { id: 'thumbs', label: strings.thumbnails },
    { id: 'outline', label: strings.outline },
    { id: 'bookmarks', label: strings.bookmarks }
  ];
</script>

<div class="tabs">
  {#each tabs as tab (tab.id)}
    <button
      class="tab"
      class:active={app.browseTab === tab.id}
      onclick={() => (app.browseTab = tab.id)}
    >
      {tab.label}
    </button>
  {/each}
  <span class="spacer"></span>
  <span class="count">{doc ? strings.pages(doc.pageCount) : ''}</span>
</div>

<div class="body">
  {#if app.browseTab === 'thumbs'}
    <div class="grid">
      {#each pages as page (page)}
        <button class="cell" onclick={() => onPick(page)} aria-label={`第 ${page + 1} 页`}>
          <span class="frame" class:current={page === current}>
            <Thumb {port} {page} width={92} height={130} />
          </span>
          <span class="cap" class:current={page === current}>第 {page + 1} 页</span>
        </button>
      {/each}
    </div>
  {:else if app.browseTab === 'outline'}
    {#if outline.length === 0}
      <p class="empty">{strings.outlineEmpty}</p>
    {:else}
      <ul class="outline">
        {#each outline as item, index (index)}
          <li>
            <button
              class="outline-item"
              style="padding-left:{12 + item.depth * 14}px"
              onclick={() => onPick(item.page)}
            >
              <span class="outline-title">{item.title}</span>
              <span class="outline-page">{item.page + 1}</span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  {:else if reader.bookmarks.length === 0}
    <p class="empty">{strings.bookmarkEmpty}</p>
  {:else}
    <ul class="outline">
      {#each reader.bookmarks as page (page)}
        <li>
          <button class="outline-item" onclick={() => onPick(page)}>
            <Icon name="bookmark" size={15} />
            <span class="outline-title">第 {page + 1} 页</span>
          </button>
        </li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .tabs {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: none;
    height: 44px;
    padding: 0 16px;
  }

  .tab {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    height: 30px;
    padding: 0 12px;
    border-radius: var(--r-tab);
    font-size: 12px;
    font-weight: 500;
    color: var(--muted);
  }

  .tab.active {
    background: var(--brand-soft);
    color: var(--brand);
    font-weight: 600;
  }

  .spacer {
    flex: 1 1 auto;
  }

  .count {
    font-family: 'Inter', var(--font-ui);
    font-size: 10px;
    color: var(--muted-2);
  }

  .body {
    flex: 1 1 auto;
    overflow: auto;
    padding: 6px 16px calc(16px + var(--inset-bottom));
    -webkit-overflow-scrolling: touch;
  }

  .grid {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 12px;
  }

  .cell {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
  }

  .frame {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 100%;
    height: 148px;
    overflow: hidden;
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: 6px;
  }

  .frame.current {
    border: 2px solid var(--brand);
    box-shadow: 0 0 0 2px var(--brand-soft);
  }

  .cap {
    font-size: 9.5px;
    color: var(--muted-2);
  }

  .cap.current {
    color: var(--brand);
    font-weight: 600;
  }

  .outline {
    display: flex;
    flex-direction: column;
    gap: 2px;
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .outline-item {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    padding: 11px 12px;
    border-radius: var(--r-card);
    text-align: left;
    font-size: 12.5px;
    color: var(--ink);
  }

  .outline-item:hover {
    background: var(--surface-2);
  }

  .outline-title {
    flex: 1 1 auto;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .outline-page {
    font-family: 'Inter', var(--font-ui);
    font-size: 11px;
    color: var(--muted-2);
  }

  .empty {
    margin: 40px 0;
    font-size: 12px;
    color: var(--muted-2);
    text-align: center;
  }
</style>
