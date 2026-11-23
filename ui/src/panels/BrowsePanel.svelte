<script lang="ts">
  import Icon from '../lib/Icon.svelte';
  import Thumb from '../components/Thumb.svelte';
  import { app, reader } from '../lib/state.svelte';
  import { clearThumbnailCache } from '../lib/thumbnail-scheduler';
  import { uiLog } from '../lib/ui-log';
  import type { BrowseTab } from '../lib/state.svelte';
  import { strings } from '../lib/strings';
  import type { OutlineItem, ReaderPort } from '../lib/port';

  interface Props {
    port: ReaderPort;
    current: number;
    onPick: (page: number) => void;
    /** Hide the built-in tab row when the surrounding shell provides its own header. */
    bare?: boolean;
    /** Thumbnail size in CSS px (the desktop panel uses larger cells). */
    thumbWidth?: number;
    thumbHeight?: number;
  }

  const {
    port,
    current,
    onPick,
    bare = false,
    thumbWidth = 92,
    thumbHeight = 130
  }: Props = $props();

  const doc = $derived(reader.doc);
  /** Cache key for thumbnails: a new document (or a reload) invalidates the previous ones. */
  const thumbVersion = $derived(`${doc?.name ?? ''}:${reader.reloadToken}`);

  // Drop the previous document's thumbnails instead of letting them occupy the LRU.
  $effect(() => {
    void thumbVersion;
    clearThumbnailCache();
  });

  /**
   * A new document must not inherit the previous one's visible set or scroll position: the cells
   * are keyed by page number, so a stale set made the panel request the pages it had visible
   * last time (typically the bottom of a long document) and never the page-1 cells on screen.
   */
  let lastDoc: unknown = null;
  $effect(() => {
    const current = reader.doc;
    if (current === lastDoc) return;
    lastDoc = current;
    // Seed the first rows so the grid paints immediately; the scroll handler adjusts from here.
    const total = current?.pageCount ?? 0;
    visiblePages = Array.from({ length: Math.min(12, total) }, (_, index) => index);
    if (body) body.scrollTop = 0;
    uiLog(`panel doc=${current?.name ?? ''} pages=${total} seed=${visiblePages.length}`);
  });
  const pages = $derived(doc ? Array.from({ length: doc.pageCount }, (_, index) => index) : []);

  let outline = $state<OutlineItem[]>([]);

  // Thumbnails are mounted lazily: a 1658-page document would otherwise create one canvas and
  // one synchronous wasm render per page when the sheet opens, which freezes the UI.
  let body = $state<HTMLDivElement | null>(null);
  let visiblePages = $state<number[]>([]);

  const visible = $derived(new Set(visiblePages));

  /** Columns and row pitch of the grid, measured from the rendered cells. */
  let cols = 2;
  let rowHeight = 190;
  /** First page of the visible window; thumbnails render top-down from here. */
  let visibleStart = $state(0);

  function measureGrid(): void {
    const grid = body?.querySelector('.grid') as HTMLElement | null;
    const cell = grid?.firstElementChild as HTMLElement | null;
    if (!grid || !cell) return;
    const style = getComputedStyle(grid);
    const gapX = parseFloat(style.columnGap) || 16;
    const gapY = parseFloat(style.rowGap) || 12;
    rowHeight = cell.offsetHeight + gapY;
    cols = Math.max(1, Math.floor((grid.clientWidth + gapX) / (cell.offsetWidth + gapX)) || 1);
  }

  /**
   * Window the grid from the scroll offset.
   *
   * The IntersectionObserver reported every one of the 1658 cells as intersecting (the grid
   * uses content-visibility, so its cells have no stable box until painted), which queued 120
   * thumbnails at once and overflowed the scheduler. Row arithmetic is deterministic.
   */
  function syncVisibleRange(): void {
    if (!body || pages.length === 0) return;
    measureGrid();
    const firstRow = Math.max(0, Math.floor(body.scrollTop / rowHeight) - 1);
    const lastRow = Math.ceil((body.scrollTop + body.clientHeight) / rowHeight) + 1;
    const start = firstRow * cols;
    visibleStart = start;
    const end = Math.min(pages.length, (lastRow + 1) * cols);
    if (start >= end) return;
    const wanted = new Set(visiblePages);
    for (let page = start; page < end; page += 1) wanted.add(page);
    let next = [...wanted].sort((a, b) => a - b);
    if (next.length > 150) {
      next = next
        .filter((page) => Math.abs(page - current) <= 90)
        .slice(0, 150)
        .sort((a, b) => a - b);
    }
    if (next.length !== visiblePages.length) {
      visiblePages = next;
      uiLog(`panel visible -> ${visiblePages.length} (rows ${firstRow}-${lastRow})`);
    }
  }

  let scrollFrame = 0;
  function onPanelScroll(): void {
    if (scrollFrame) return;
    scrollFrame = requestAnimationFrame(() => {
      scrollFrame = 0;
      syncVisibleRange();
    });
  }

  // Recompute when the grid appears, the document changes, or the panel is resized.
  $effect(() => {
    void pages.length;
    void current;
    body;
    syncVisibleRange();
  });

  $effect(() => {
    const root = body;
    if (!root) return;
    const observer = new ResizeObserver(() => syncVisibleRange());
    observer.observe(root);
    return () => observer.disconnect();
  });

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

<div class="panel-root">
<div class="tabs" class:hidden={bare}>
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

<div class="body" bind:this={body} onscroll={onPanelScroll}>
  {#if app.browseTab === 'thumbs'}
    <div class="grid">
      {#each pages as page (page)}
        <button
          class="cell"
          onclick={() => onPick(page)}
          aria-label={`第 ${page + 1} 页`}
        >
          <span class="frame" class:current={page === current}>
            {#if visible.has(page)}
              <Thumb
                {port}
                {page}
                width={thumbWidth}
                height={thumbHeight}
                version={thumbVersion}
                priority={(page === current ? 2000 : 0) +
                  Math.max(0, 1000 - Math.abs(page - visibleStart))}
              />
            {:else}
              <span class="placeholder">{page + 1}</span>
            {/if}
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

  .tabs.hidden {
    display: none;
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

  .panel-root {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }

  .body {
    flex: 1 1 auto;
    min-height: 0;
    overflow: auto;
    padding: 6px 16px calc(16px + var(--inset-bottom));
    -webkit-overflow-scrolling: touch;
  }

  .grid {
    display: grid;
    grid-template-columns: repeat(var(--thumb-cols, 3), 1fr);
    column-gap: 16px;
    row-gap: 12px;
  }

  .cell {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    /* Let the browser skip layout/paint for rows that are far off-screen. */
    content-visibility: auto;
    contain-intrinsic-size: auto 190px;
  }

  .frame {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 100%;
    height: var(--thumb-frame-h, 148px);
    overflow: hidden;
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: 6px;
  }

  .frame.current {
    border: 2px solid var(--brand);
    box-shadow: 0 0 0 2px var(--brand-soft);
  }

  .placeholder {
    font-family: 'Inter', var(--font-ui);
    font-size: 11px;
    color: var(--muted-2);
  }

  .cap {
    font-size: 10px;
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
