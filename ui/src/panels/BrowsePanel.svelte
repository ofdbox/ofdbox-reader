<script lang="ts">
  import { untrack } from 'svelte';
  import Icon from '../lib/Icon.svelte';
  import Thumb from '../components/Thumb.svelte';
  import { app, reader, showToast } from '../lib/state.svelte';
  import { formatBytes } from '../lib/format';
  import { clearThumbnailCache } from '../lib/thumbnail-scheduler';
  import { uiLog } from '../lib/ui-log';
  import type { BrowseTab } from '../lib/state.svelte';
  import { strings } from '../lib/strings';
  import type { AttachmentInfo, OutlineItem, ReaderPort } from '../lib/port';

  interface Props {
    port: ReaderPort;
    current: number;
    onPick: (page: number) => void;
    /** Hide the built-in tab row when the surrounding shell provides its own header. */
    bare?: boolean;
    /** Thumbnail size in CSS px (the desktop panel uses larger cells). */
    thumbWidth?: number;
    thumbHeight?: number;
    /** Restrict the visible tabs, e.g. the mobile drawer hides attachments. */
    allowedTabs?: BrowseTab[];
    /** Force the active tab for single-purpose sheets (e.g. attachments only). */
    tab?: BrowseTab;
    /** Scroll the thumbnails to the current page when the panel opens. */
    revealCurrent?: boolean;
  }

  const {
    port,
    current,
    onPick,
    bare = false,
    thumbWidth = 92,
    thumbHeight = 130,
    allowedTabs,
    tab,
    revealCurrent = false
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
  let attachments = $state<AttachmentInfo[]>([]);
  let savingAttachment = $state<number | null>(null);

  // Thumbnails are mounted lazily: a 1658-page document would otherwise create one canvas and
  // one synchronous wasm render per page when the sheet opens, which freezes the UI.
  let body = $state<HTMLDivElement | null>(null);
  let visiblePages = $state<number[]>([]);

  const visible = $derived(new Set(visiblePages));

  /**
   * The grid's columns and row pitch are not assumed: the window is computed from the real
   * offset of every cell, because a measured column count disagreed with the CSS at some panel
   * widths and skipped every other page.
   */
  let visibleStart = $state(0);

  function syncVisibleRange(): void {
    if (!body || pages.length === 0) return;
    const grid = body.querySelector('.grid') as HTMLElement | null;
    if (!grid) return;

    const top = body.scrollTop;
    const height = body.clientHeight;
    // One screen of margin above and below, so the next rows are ready before they scroll in.
    const margin = height;
    const wanted = new Set(visiblePages);
    let first = Number.POSITIVE_INFINITY;

    for (const node of Array.from(grid.children) as HTMLElement[]) {
      const page = Number(node.dataset.page ?? '-1');
      if (page < 0) continue;
      const cellTop = node.offsetTop;
      const cellBottom = cellTop + node.offsetHeight;
      if (cellBottom < top - margin || cellTop > top + height + margin) continue;
      wanted.add(page);
      if (page < first) first = page;
    }
    if (!Number.isFinite(first)) return;
    visibleStart = first;

    let next = [...wanted].sort((a, b) => a - b);
    if (next.length > 150) {
      next = next
        .filter((page) => Math.abs(page - first) <= 90)
        .slice(0, 150)
        .sort((a, b) => a - b);
    }
    if (next.length !== visiblePages.length) {
      visiblePages = next;
      uiLog(`panel visible -> ${visiblePages.length} (from page ${first + 1})`);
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

  // Attachment lists belong to a document, so reload whenever a document is opened.
  $effect(() => {
    void doc;
    void reader.reloadToken;
    let alive = true;
    attachments = [];
    port
      .attachments()
      .then((items) => {
        if (alive) attachments = items;
      })
      .catch((error) => {
        if (!alive) return;
        attachments = [];
        uiLog(`attachments failed: ${String(error)}`);
      });
    return () => {
      alive = false;
    };
  });

  function attachmentDetails(attachment: AttachmentInfo): string {
    const size = attachment.size > 0 ? formatBytes(attachment.size) : '0 B';
    return [attachment.format, size].filter(Boolean).join(' · ');
  }

  async function saveAttachment(attachment: AttachmentInfo): Promise<void> {
    if (savingAttachment !== null) return;
    savingAttachment = attachment.id;
    try {
      const saved = await port.saveAttachment(attachment.id, attachment.name);
      if (saved) showToast(strings.attachmentSaved(attachment.name));
    } catch (error) {
      uiLog(`attachment save failed: ${String(error)}`);
      showToast(strings.attachmentSaveFailed(attachment.name));
    } finally {
      savingAttachment = null;
    }
  }

  const allTabs: { id: BrowseTab; label: string }[] = $derived([
    { id: 'thumbs', label: strings.thumbnails },
    { id: 'outline', label: strings.outline },
    { id: 'attachments', label: strings.attachments },
    { id: 'bookmarks', label: strings.bookmarks }
  ]);
  const visibleTabs = $derived(
    allowedTabs ? allTabs.filter((entry) => allowedTabs.includes(entry.id)) : allTabs
  );
  /** A forced tab serves single-purpose sheets; otherwise restrict to the allowed set. */
  const activeTab = $derived(
    tab ??
      (allowedTabs && !allowedTabs.includes(app.browseTab)
        ? (allowedTabs[0] ?? 'thumbs')
        : app.browseTab)
  );

  function chooseTab(next: BrowseTab): void {
    if (tab) return;
    app.browseTab = next;
  }

  // The mobile drawer opens on the current page instead of the top of a long document.
  $effect(() => {
    if (!revealCurrent || activeTab !== 'thumbs' || !body || pages.length === 0) return;
    const cell = body.querySelector<HTMLElement>(`.cell[data-page="${current}"]`);
    if (!cell) return;
    const bodyRect = body.getBoundingClientRect();
    const cellRect = cell.getBoundingClientRect();
    const top = Math.max(0, body.scrollTop + cellRect.top - bodyRect.top - 8);
    if (body.scrollTop !== top) body.scrollTop = top;
    untrack(() => syncVisibleRange());
  });
</script>

<div class="panel-root">
<div class="tabs" class:hidden={bare}>
  {#each visibleTabs as entry (entry.id)}
    <button
      class="tab"
      class:active={activeTab === entry.id}
      onclick={() => chooseTab(entry.id)}
    >
      {entry.label}
    </button>
  {/each}
  <span class="spacer"></span>
  <span class="count"
    >{doc
      ? activeTab === 'attachments'
        ? strings.items(attachments.length)
        : strings.pages(doc.pageCount)
      : ''}</span
  >
</div>

<div class="body" bind:this={body} onscroll={onPanelScroll}>
  {#if activeTab === 'thumbs'}
    <div class="grid">
      {#each pages as page (page)}
        <button
          class="cell"
          data-page={page}
          onclick={() => onPick(page)}
          aria-label={strings.pageLabel(page + 1)}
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
          <span class="cap" class:current={page === current}>{strings.pageLabel(page + 1)}</span>
        </button>
      {/each}
    </div>
  {:else if activeTab === 'outline'}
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
  {:else if activeTab === 'attachments'}
    {#if attachments.length === 0}
      <p class="empty">{strings.attachmentsEmpty}</p>
    {:else}
      <ul class="attachments">
        {#each attachments as attachment (attachment.id)}
          <li class="attachment">
            <span class="attachment-icon"><Icon name="file" size={16} /></span>
            <span class="attachment-text">
              <span class="attachment-name" title={attachment.name}>{attachment.name}</span>
              {#if attachmentDetails(attachment)}
                <span class="attachment-meta">{attachmentDetails(attachment)}</span>
              {/if}
            </span>
            <button
              class="attachment-save"
              onclick={() => saveAttachment(attachment)}
              disabled={savingAttachment !== null}
              title={strings.saveAttachment}
              aria-label={`${strings.saveAttachment} ${attachment.name}`}
            >
              <Icon name="download" size={15} />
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
            <span class="outline-title">{strings.pageLabel(page + 1)}</span>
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
    grid-template-columns: repeat(var(--thumb-cols, 3), minmax(0, 1fr));
    column-gap: 16px;
    row-gap: 12px;
  }

  .cell {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    min-width: 0;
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

  .attachments {
    display: flex;
    flex-direction: column;
    gap: 2px;
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .attachment {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 9px 8px 9px 12px;
    border-radius: var(--r-card);
  }

  .attachment:hover {
    background: var(--surface-2);
  }

  .attachment-icon {
    display: inline-flex;
    flex: none;
    color: var(--muted);
  }

  .attachment-text {
    display: flex;
    flex: 1 1 auto;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .attachment-name {
    overflow: hidden;
    font-size: 12.5px;
    color: var(--ink);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .attachment-meta {
    overflow: hidden;
    font-family: 'Inter', var(--font-ui);
    font-size: 10.5px;
    color: var(--muted-2);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .attachment-save {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 30px;
    height: 30px;
    border-radius: var(--r-tab);
    color: var(--muted);
  }

  .attachment-save:hover:not(:disabled) {
    background: var(--brand-soft);
    color: var(--brand);
  }

  .attachment-save:disabled {
    opacity: 0.45;
  }

  .empty {
    margin: 40px 0;
    font-size: 12px;
    color: var(--muted-2);
    text-align: center;
  }
</style>
