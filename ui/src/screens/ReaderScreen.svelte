<script lang="ts">
  import { onMount } from 'svelte';
  import TopBar from '../components/TopBar.svelte';
  import PagePill from '../components/PagePill.svelte';
  import Sheet from '../components/Sheet.svelte';
  import BrowsePanel from '../panels/BrowsePanel.svelte';
  import SearchPanel from '../panels/SearchPanel.svelte';
  import MorePanel from '../panels/MorePanel.svelte';
  import type { MoreAction } from '../lib/more-actions';
  import SettingsPanel from '../panels/SettingsPanel.svelte';
  import {
    app,
    isBookmarked,
    reader,
    showToast,
    toggleBookmark,
    toggleTheme
  } from '../lib/state.svelte';
  import { strings } from '../lib/strings';
  import {
    clampZoom,
    dpiBucket,
    dpiForZoom,
    fitWidthZoom,
    pageDeviceSize,
    tileBoundary,
    tileGrid,
    TILE_PX
  } from '../lib/geometry';
  import type { PageSize } from '../lib/geometry';
  import type { ReaderPort, TileKey, TileSlot } from '../lib/port';

  interface Props {
    port: ReaderPort;
  }

  const { port }: Props = $props();

  const dpr = Math.max(1, Math.min(2, window.devicePixelRatio || 1));

  let stage = $state<HTMLDivElement | null>(null);
  let viewport = $state({ w: 390, h: 640 });
  let mounted = $state<TileSlot[]>([]);

  const doc = $derived(reader.doc);
  const count = $derived(doc?.pageCount ?? 0);
  const pageIndex = $derived(count > 0 ? Math.min(reader.page, count - 1) : 0);
  const pageMm: PageSize = $derived(
    doc && doc.pageSizesMm.length > 0
      ? doc.pageSizesMm[Math.min(pageIndex, doc.pageSizesMm.length - 1)]
      : [210, 297]
  );
  const zoom = $derived(reader.zoom);
  const dpi = $derived(dpiBucket(dpiForZoom(zoom, dpr)));
  const device: PageSize = $derived(pageDeviceSize(pageMm, dpi));
  const grid = $derived(tileGrid(device));
  const pageCss = $derived({ w: device[0] / dpr, h: device[1] / dpr });
  const contentW = $derived(Math.max(viewport.w, pageCss.w + 24));
  const contentH = $derived(Math.max(viewport.h, pageCss.h + 24));
  const pageX = $derived((contentW - pageCss.w) / 2);
  const pageY = $derived((contentH - pageCss.h) / 2);
  const progress = $derived(count > 0 ? (pageIndex + 1) / count : 0);

  // ---------------------------------------------------------------- tile cache

  const TILE_BUDGET_BYTES = 24 * 1024 * 1024;

  let generation = 0;
  const bitmaps = new Map<string, ImageBitmap>();
  const inflight = new Set<string>();
  const canvases = new Map<string, HTMLCanvasElement>();

  const keyId = (key: TileKey): string => `${key.page}/${key.dpi}/${key.col}/${key.row}`;

  function dropBitmaps(): void {
    generation += 1;
    for (const bitmap of bitmaps.values()) bitmap.close();
    bitmaps.clear();
    inflight.clear();
  }

  function trimBitmaps(): void {
    let bytes = 0;
    const wanted = new Set(mounted.map((slot) => keyId(slot.key)));
    const keys = [...bitmaps.keys()];
    for (const key of keys) {
      const bitmap = bitmaps.get(key);
      bytes += (bitmap?.width ?? 0) * (bitmap?.height ?? 0) * 4;
      if (bytes > TILE_BUDGET_BYTES && !wanted.has(key)) {
        bitmap?.close();
        bitmaps.delete(key);
        bytes -= (bitmap?.width ?? 0) * (bitmap?.height ?? 0) * 4;
      }
    }
  }

  function drawTile(canvas: HTMLCanvasElement, bitmap: ImageBitmap): void {
    if (canvas.width !== bitmap.width) canvas.width = bitmap.width;
    if (canvas.height !== bitmap.height) canvas.height = bitmap.height;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    ctx.drawImage(bitmap, 0, 0);
  }

  function requestTile(key: TileKey): void {
    const id = keyId(key);
    if (bitmaps.has(id) || inflight.has(id)) return;
    inflight.add(id);
    const at = generation;
    port
      .tile(key)
      .then((bitmap) => {
        inflight.delete(id);
        if (at !== generation) {
          bitmap.close();
          return;
        }
        bitmaps.set(id, bitmap);
        const canvas = canvases.get(id);
        if (canvas) drawTile(canvas, bitmap);
        trimBitmaps();
      })
      .catch(() => {
        inflight.delete(id);
      });
  }

  /** Svelte action: bind a tile canvas to the cache entry of its slot. */
  function tileCanvas(canvas: HTMLCanvasElement, slot: TileSlot) {
    const id = keyId(slot.key);
    canvases.set(id, canvas);
    const bitmap = bitmaps.get(id);
    if (bitmap) drawTile(canvas, bitmap);
    else requestTile(slot.key);
    return {
      destroy() {
        canvases.delete(id);
      }
    };
  }

  // ------------------------------------------------------------------- layout

  function syncTiles(): void {
    if (!doc) {
      mounted = [];
      return;
    }
    const el = stage;
    const scrollX = el ? el.scrollLeft : 0;
    const scrollY = el ? el.scrollTop : 0;
    const viewX0 = scrollX - pageX;
    const viewY0 = scrollY - pageY;
    const viewX1 = viewX0 + viewport.w;
    const viewY1 = viewY0 + viewport.h;

    if (viewX1 <= 0 || viewY1 <= 0 || viewX0 >= pageCss.w || viewY0 >= pageCss.h) {
      mounted = [];
      return;
    }

    const col0 = Math.max(0, Math.floor((viewX0 * dpr) / TILE_PX) - 1);
    const col1 = Math.min(grid.cols - 1, Math.floor((viewX1 * dpr) / TILE_PX) + 1);
    const row0 = Math.max(0, Math.floor((viewY0 * dpr) / TILE_PX) - 1);
    const row1 = Math.min(grid.rows - 1, Math.floor((viewY1 * dpr) / TILE_PX) + 1);

    const slots: TileSlot[] = [];
    for (let row = row0; row <= row1; row += 1) {
      for (let col = col0; col <= col1; col += 1) {
        const x = tileBoundary(col, dpr);
        const y = tileBoundary(row, dpr);
        const right = tileBoundary(col + 1, dpr);
        const bottom = tileBoundary(row + 1, dpr);
        slots.push({
          key: { page: pageIndex, dpi, col, row },
          x,
          y,
          w: Math.max(1, right - x),
          h: Math.max(1, bottom - y)
        });
      }
    }
    mounted = slots;
    for (const slot of slots) requestTile(slot.key);
  }

  let frame = 0;
  function scheduleSync(): void {
    if (frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      syncTiles();
    });
  }

  let lastDpi = 0;

  $effect(() => {
    // Re-run when the tile grid, the page or the viewport changes.
    void pageIndex;
    void dpi;
    void viewport.w;
    void viewport.h;
    if (lastDpi !== dpi) {
      lastDpi = dpi;
      dropBitmaps();
    }
    syncTiles();
  });

  $effect(() => {
    if (!doc || !reader.fitMode) return;
    reader.zoom = fitWidthZoom(viewport.w, doc.pageSizesMm);
  });

  onMount(() => {
    const el = stage;
    if (!el) return;
    const observer = new ResizeObserver(() => {
      viewport = { w: el.clientWidth, h: el.clientHeight };
      scheduleSync();
    });
    observer.observe(el);
    viewport = { w: el.clientWidth, h: el.clientHeight };
    return () => observer.disconnect();
  });

  // ------------------------------------------------------------------ actions

  function goTo(page: number): void {
    if (!doc) return;
    reader.page = Math.max(0, Math.min(doc.pageCount - 1, page));
    if (stage) stage.scrollTo({ top: 0, behavior: 'auto' });
    centerScroll();
    scheduleSync();
  }

  /** Keep the page horizontally centred after a zoom or page change. */
  function centerScroll(): void {
    const el = stage;
    if (!el) return;
    el.scrollLeft = Math.max(0, (contentW - viewport.w) / 2);
  }

  function zoomBy(factor: number): void {
    reader.fitMode = false;
    reader.zoom = clampZoom(reader.zoom * factor);
    requestAnimationFrame(centerScroll);
  }

  function resetFit(): void {
    if (!doc) return;
    reader.fitMode = true;
    reader.zoom = fitWidthZoom(viewport.w, doc.pageSizesMm);
    requestAnimationFrame(centerScroll);
  }

  // Touch gestures: double tap toggles fit <-> 2x, a horizontal swipe turns the page
  // while the page has no horizontal scroll extent.
  let pressStart: { id: number; x: number; y: number } | null = null;
  let lastTap = 0;

  function onStagePointerDown(event: PointerEvent): void {
    if (event.pointerType !== 'touch') return;
    pressStart = { id: event.pointerId, x: event.clientX, y: event.clientY };
  }

  function onStagePointerUp(event: PointerEvent): void {
    if (event.pointerType !== 'touch') return;
    const start = pressStart;
    pressStart = null;

    if (start && start.id === event.pointerId) {
      const dx = event.clientX - start.x;
      const dy = event.clientY - start.y;
      if (Math.abs(dx) > 60 && Math.abs(dy) < 40 && pageCss.w <= viewport.w + 1) {
        lastTap = 0;
        goTo(pageIndex + (dx < 0 ? 1 : -1));
        return;
      }
    }

    const now = Date.now();
    if (now - lastTap < 280) {
      lastTap = 0;
      if (reader.fitMode) {
        reader.fitMode = false;
        reader.zoom = clampZoom(reader.zoom * 2);
      } else {
        resetFit();
      }
      requestAnimationFrame(centerScroll);
      return;
    }
    lastTap = now;
  }

  function handleMore(action: MoreAction): void {
    switch (action) {
      case 'outline':
        app.browseTab = 'outline';
        app.sheet = 'browse';
        break;
      case 'thumbs':
        app.browseTab = 'thumbs';
        app.sheet = 'browse';
        break;
      case 'search':
        app.sheet = 'search';
        break;
      case 'bookmark':
        toggleBookmark(pageIndex);
        showToast(isBookmarked(pageIndex) ? `已添加第 ${pageIndex + 1} 页书签` : '已移除书签');
        break;
      case 'theme':
        toggleTheme();
        break;
      case 'share':
      case 'export':
        showToast('该功能在 Tauri 打包版可用');
        break;
      case 'settings':
        app.sheet = 'settings';
        break;
    }
  }

  function closeReader(): void {
    app.screen = 'home';
    app.sheet = null;
    void port.close();
  }
</script>

<TopBar
  title={doc?.name ?? strings.appName}
  onBack={closeReader}
  onSearch={() => (app.sheet = 'search')}
  onMore={() => (app.sheet = 'more')}
/>
<div class="hairline"></div>

<main
  class="stage"
  bind:this={stage}
  onscroll={scheduleSync}
  onpointerdown={onStagePointerDown}
  onpointerup={onStagePointerUp}
>
  <div class="content" style="width:{contentW}px;height:{contentH}px">
    <div
      class="page"
      style="left:{pageX}px;top:{pageY}px;width:{pageCss.w}px;height:{pageCss.h}px"
    >
      {#each mounted as slot (keyId(slot.key))}
        <canvas
          use:tileCanvas={slot}
          class="tile"
          style="left:{slot.x}px;top:{slot.y}px;width:{slot.w}px;height:{slot.h}px"
        ></canvas>
      {/each}
    </div>
  </div>
</main>

<div class="pill-row">
  <PagePill
    page={pageIndex + 1}
    {count}
    {zoom}
    onPrev={() => goTo(pageIndex - 1)}
    onNext={() => goTo(pageIndex + 1)}
    onZoomOut={() => zoomBy(1 / 1.25)}
    onZoomIn={() => zoomBy(1.25)}
  />
</div>
<div class="progress"><span class="fill" style="width:{progress * 100}%"></span></div>

<Sheet open={app.sheet === 'browse'} onClose={() => (app.sheet = null)}>
  <BrowsePanel {port} current={pageIndex} onPick={goTo} />
</Sheet>

<Sheet open={app.sheet === 'search'} full onClose={() => (app.sheet = null)}>
  <SearchPanel
    {port}
    onBack={() => (app.sheet = null)}
    onPick={(page) => {
      goTo(page);
      app.sheet = null;
    }}
  />
</Sheet>

<Sheet open={app.sheet === 'more'} onClose={() => (app.sheet = null)}>
  <MorePanel
    page={pageIndex + 1}
    {count}
    {zoom}
    night={app.theme === 'dark'}
    onAction={handleMore}
  />
</Sheet>

<Sheet open={app.sheet === 'settings'} onClose={() => (app.sheet = null)}>
  <SettingsPanel />
</Sheet>

<style>
  .stage {
    position: relative;
    flex: 1 1 auto;
    overflow: auto;
    background: var(--stage);
    touch-action: pan-y;
    -webkit-overflow-scrolling: touch;
    overscroll-behavior: contain;
  }

  .content {
    position: relative;
  }

  .page {
    position: absolute;
    background: #fff;
    border-radius: var(--r-page);
    box-shadow: var(--shadow-page);
  }

  .tile {
    position: absolute;
    display: block;
    pointer-events: none;
    user-select: none;
  }

  .pill-row {
    position: absolute;
    left: 0;
    right: 0;
    bottom: calc(19px + var(--inset-bottom));
    display: flex;
    justify-content: center;
    pointer-events: none;
  }

  .pill-row :global(.pill) {
    pointer-events: auto;
  }

  .progress {
    position: absolute;
    left: 0;
    right: 0;
    bottom: var(--inset-bottom);
    height: 2px;
    background: var(--track);
  }

  .progress .fill {
    display: block;
    height: 100%;
    background: var(--brand);
    transition: width 160ms ease;
  }
</style>
