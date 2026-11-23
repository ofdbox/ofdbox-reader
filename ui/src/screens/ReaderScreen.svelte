<script lang="ts">
  import { onMount } from 'svelte';
  import TopBar from '../components/TopBar.svelte';
  import PagePill from '../components/PagePill.svelte';
  import Sheet from '../components/Sheet.svelte';
  import BrowsePanel from '../panels/BrowsePanel.svelte';
  import SearchPanel from '../panels/SearchPanel.svelte';
  import MorePanel from '../panels/MorePanel.svelte';
  import MenuBar from '../components/MenuBar.svelte';
  import type { Menu } from '../lib/menu';
  import type { MoreAction } from '../lib/more-actions';
  import { isTauri } from '../lib/engine-select';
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
    fitPageZoom,
    fitSpreadZoom,
    fitWidthZoom,
    pageLayouts,
    spreadLayouts,
    tileGrid,
    tileRect
  } from '../lib/geometry';
  import type { ReaderPort, TileKey, TileSlot } from '../lib/port';

  interface Props {
    port: ReaderPort;
    /** `desktop` renders the sidebar/toolbar shell; `mobile` keeps the phone chrome. */
    shell?: 'mobile' | 'desktop';
  }

  const { port, shell = 'mobile' }: Props = $props();

  const dpr = Math.max(1, Math.min(2, window.devicePixelRatio || 1));

  /** Tiles mounted beyond the viewport, in CSS px, so scrolling does not show holes. */
  const TILE_MARGIN = 320;

  /** One page of the column plus the tiles currently mounted for it. */
  interface PageTiles {
    page: number;
    x: number;
    y: number;
    w: number;
    h: number;
    slots: TileSlot[];
  }

  let stage = $state<HTMLElement | null>(null);
  let viewport = $state({ w: 390, h: 640 });
  let mounted = $state<PageTiles[]>([]);
  /** Desktop rail: whether the search tab is showing instead of the outline/thumbnails. */
  let railSearch = $state(false);

  const doc = $derived(reader.doc);
  const count = $derived(doc?.pageCount ?? 0);
  const pageIndex = $derived(count > 0 ? Math.min(reader.page, count - 1) : 0);
  const zoom = $derived(reader.zoom);

  // Continuous mode lays out every page; single-page mode only the current one. The desktop
  // shell can pair pages into spreads, which keeps the same column semantics.
  const layout = $derived(
    shell === 'desktop' && reader.spread && reader.continuous
      ? spreadLayouts(doc?.pageSizesMm ?? [], zoom, dpr, viewport.w)
      : pageLayouts(
          doc?.pageSizesMm ?? [],
          zoom,
          dpr,
          viewport.w,
          reader.continuous ? undefined : pageIndex
        )
  );
  const progress = $derived(count > 0 ? (pageIndex + 1) / count : 0);

  /** Whether the document is larger than the viewport, i.e. dragging can pan it. */
  const canPan = $derived(
    layout.totalWidth > viewport.w + 1 || layout.totalHeight > viewport.h + 1
  );

  /** Mouse drag-to-pan (touch panning is handled by the scroll container itself). */
  let dragging = $state(false);
  let dragOrigin = { x: 0, y: 0, left: 0, top: 0 };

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
    const wanted = new Set(mounted.flatMap((page) => page.slots.map((slot) => keyId(slot.key))));
    for (const key of [...bitmaps.keys()]) {
      const bitmap = bitmaps.get(key);
      const size = (bitmap?.width ?? 0) * (bitmap?.height ?? 0) * 4;
      bytes += size;
      if (bytes > TILE_BUDGET_BYTES && !wanted.has(key)) {
        bitmap?.close();
        bitmaps.delete(key);
        bytes -= size;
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
    const bitmap = findBitmap(slot.key);
    if (bitmap) drawTile(canvas, bitmap);
    // Always ask for the exact DPI: the fallback above is a scaled copy of a neighbouring
    // bucket, replaced as soon as the sharp tile lands.
    if (!bitmaps.has(id)) requestTile(slot.key);
    return {
      destroy() {
        canvases.delete(id);
      }
    };
  }

  /** Exact bitmap, or the same page/tile from another DPI bucket (shown scaled). */
  function findBitmap(key: TileKey): ImageBitmap | undefined {
    const exact = bitmaps.get(keyId(key));
    if (exact) return exact;
    const prefix = `${key.page}/`;
    const suffix = `/${key.col}/${key.row}`;
    for (const [id, bitmap] of bitmaps) {
      if (id.startsWith(prefix) && id.endsWith(suffix)) return bitmap;
    }
    return undefined;
  }

  // ------------------------------------------------------------------- layout

  function syncTiles(): void {
    if (!doc) {
      mounted = [];
      return;
    }
    const el = stage;
    const scrollY = el ? el.scrollTop : 0;
    const top = scrollY - TILE_MARGIN;
    const bottom = scrollY + viewport.h + TILE_MARGIN;

    const pages: PageTiles[] = [];
    for (const page of layout.pages) {
      if (page.y + page.h < top || page.y > bottom) continue;
      const { cols, rows } = tileGrid(page.device);
      const slots: TileSlot[] = [];
      for (let row = 0; row < rows; row += 1) {
        for (let col = 0; col < cols; col += 1) {
          const rect = tileRect(page.device, dpr, col, row);
          const tileTop = page.y + rect.y;
          if (tileTop + rect.h < top || tileTop > bottom) continue;
          slots.push({ key: { page: page.page, dpi: page.dpi, col, row }, ...rect });
        }
      }
      if (slots.length === 0) continue;
      pages.push({ page: page.page, x: page.x, y: page.y, w: page.w, h: page.h, slots });
      for (const slot of slots) requestTile(slot.key);
    }
    mounted = pages;
  }

  let frame = 0;
  function scheduleSync(): void {
    if (frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      syncTiles();
    });
  }

  let lastDoc: unknown = null;

  $effect(() => {
    void layout;
    void viewport.w;
    void viewport.h;
    // A new document invalidates every cached tile; a zoom only changes the DPI bucket, and
    // the old buckets stay cached so the canvases can show a scaled copy until the sharp
    // tiles arrive (no blank page while a pinch settles).
    if (lastDoc !== reader.doc) {
      lastDoc = reader.doc;
      dropBitmaps();
    }
    syncTiles();
  });

  $effect(() => {
    if (!doc || !reader.fitMode) return;
    reader.zoom =
      reader.spread && reader.continuous
        ? fitSpreadZoom(viewport.w, doc.pageSizesMm)
        : fitWidthZoom(viewport.w, doc.pageSizesMm);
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

  /** Page whose slot contains the viewport centre (continuous mode). */
  function pageAtCentre(scrollY: number): number {
    const probe = scrollY + viewport.h / 2;
    let current = layout.pages[0]?.page ?? 0;
    for (const page of layout.pages) {
      if (page.y <= probe) current = page.page;
      else break;
    }
    return current;
  }

  function handleScroll(): void {
    if (reader.continuous) {
      const next = pageAtCentre(stage?.scrollTop ?? 0);
      if (next !== reader.page) reader.page = next;
    }
    scheduleSync();
  }

  function goTo(page: number): void {
    if (!doc) return;
    const target = Math.max(0, Math.min(doc.pageCount - 1, page));
    reader.page = target;
    if (!reader.continuous) {
      stage?.scrollTo({ top: 0, left: 0 });
      scheduleSync();
      return;
    }
    const slot = layout.pages.find((entry) => entry.page === target);
    if (slot && stage) stage.scrollTo({ top: Math.max(0, slot.y - 8), left: stage.scrollLeft });
    scheduleSync();
  }

  /** A point of a page kept under a fixed viewport position across a zoom change. */
  interface ZoomAnchor {
    page: number;
    /** Position inside the page, 0..1. */
    fx: number;
    fy: number;
    /** Viewport position to keep it at (CSS px from the stage's top-left). */
    viewX: number;
    viewY: number;
  }

  /** Capture the page point currently under (viewX, viewY) of the stage. */
  function captureAnchor(viewX: number, viewY: number): ZoomAnchor | null {
    const el = stage;
    if (!el || layout.pages.length === 0) return null;
    const x = el.scrollLeft + viewX;
    const y = el.scrollTop + viewY;
    const page =
      layout.pages.find(
        (entry) => y >= entry.y && y <= entry.y + entry.h && x >= entry.x && x <= entry.x + entry.w
      ) ?? layout.pages.find((entry) => y >= entry.y && y <= entry.y + entry.h);
    if (!page) return null;
    return {
      page: page.page,
      fx: Math.min(1, Math.max(0, (x - page.x) / page.w)),
      fy: Math.min(1, Math.max(0, (y - page.y) / page.h)),
      viewX,
      viewY
    };
  }

  /** Put the anchored page point back under the same viewport position after a zoom. */
  function applyAnchor(anchor: ZoomAnchor): void {
    requestAnimationFrame(() => {
      const el = stage;
      if (!el) return;
      const page = layout.pages.find((entry) => entry.page === anchor.page);
      if (!page) return;
      el.scrollLeft = Math.max(0, page.x + anchor.fx * page.w - anchor.viewX);
      el.scrollTop = Math.max(0, page.y + anchor.fy * page.h - anchor.viewY);
      scheduleSync();
    });
  }

  /** Change zoom while keeping the page point under the viewport centre in place. */
  function zoomTo(nextZoom: number): void {
    const anchor = captureAnchor(viewport.w / 2, viewport.h / 2);
    reader.zoom = clampZoom(nextZoom);
    if (anchor) applyAnchor(anchor);
  }

  function zoomBy(factor: number): void {
    reader.fitMode = false;
    zoomTo(reader.zoom * factor);
  }

  // Pinch scales linearly and only commits on release.
  const pointers = new Map<number, { x: number; y: number }>();
  let pinchStartDistance = 0;
  let pinchStartZoom = $state(1);
  let pinchFocus = $state({ x: 0, y: 0 });
  let pinchAnchor: ZoomAnchor | null = null;
  let pinching = $state(false);
  let previewScale = $state(1);

  function distance(a: { x: number; y: number }, b: { x: number; y: number }): number {
    return Math.hypot(a.x - b.x, a.y - b.y);
  }

  function twoPointers(): [{ x: number; y: number }, { x: number; y: number }] | null {
    const values = [...pointers.values()];
    return values.length >= 2 ? [values[0], values[1]] : null;
  }

  function onStagePointerDown(event: PointerEvent): void {
    if (event.pointerType === 'mouse') {
      // Drag to pan once the page is bigger than the viewport.
      if (event.button !== 0 || !canPan) return;
      dragging = true;
      dragOrigin = {
        x: event.clientX,
        y: event.clientY,
        left: stage?.scrollLeft ?? 0,
        top: stage?.scrollTop ?? 0
      };
      stage?.setPointerCapture(event.pointerId);
      event.preventDefault();
      return;
    }
    if (event.pointerType !== 'touch') return;
    pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
    if (pointers.size === 2) {
      const pair = twoPointers();
      const el = stage;
      if (!pair || !el) return;
      pinchStartDistance = Math.max(1, distance(pair[0], pair[1]));
      pinchStartZoom = reader.zoom;
      const midX = (pair[0].x + pair[1].x) / 2;
      const midY = (pair[0].y + pair[1].y) / 2;
      const rect = el.getBoundingClientRect();
      pinchFocus = {
        x: (el.scrollLeft + midX - rect.left) / reader.zoom,
        y: (el.scrollTop + midY - rect.top) / reader.zoom
      };
      pinchAnchor = captureAnchor(midX - rect.left, midY - rect.top);
      pinching = true;
      previewScale = 1;
    }
  }

  function onStagePointerMove(event: PointerEvent): void {
    if (dragging) {
      const el = stage;
      if (!el) return;
      el.scrollLeft = dragOrigin.left - (event.clientX - dragOrigin.x);
      el.scrollTop = dragOrigin.top - (event.clientY - dragOrigin.y);
      return;
    }
    if (!pointers.has(event.pointerId)) return;
    pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
    if (!pinching) return;
    const pair = twoPointers();
    if (!pair) return;
    const scale = distance(pair[0], pair[1]) / pinchStartDistance;
    previewScale = Math.min(8, Math.max(0.1, scale));
    // The transform is applied to the content layer: no re-layout, no tile work, so the
    // gesture tracks the fingers instead of stalling on a re-render.
    if (event.cancelable) event.preventDefault();
  }

  function endPointer(event: PointerEvent): void {
    if (dragging) {
      dragging = false;
      stage?.releasePointerCapture?.(event.pointerId);
      scheduleSync();
      return;
    }
    pointers.delete(event.pointerId);
    if (pinching && pointers.size < 2) {
      const ratio = previewScale;
      pinching = false;
      previewScale = 1;
      if (Math.abs(ratio - 1) > 0.02) {
        reader.fitMode = false;
        reader.zoom = clampZoom(pinchStartZoom * ratio);
        // Keep the pinched point under the fingers: the content must not jump while the
        // new DPI bucket renders, it only sharpens.
        if (pinchAnchor) applyAnchor(pinchAnchor);
      }
      pinchAnchor = null;
      return;
    }
  }

  /** Desktop shortcuts: page navigation and zoom without touching the toolbar. */  $effect(() => {
    if (shell !== 'desktop') return;
    const onKey = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'o') {
        openFromMenu();
        event.preventDefault();
        return;
      }
      if (event.altKey || event.ctrlKey || event.metaKey) return;
      const target = event.target as HTMLElement | null;
      const tag = target?.tagName;
      if (tag === 'INPUT' || tag === 'TEXTAREA' || target?.isContentEditable) return;
      switch (event.key) {
        case 'ArrowLeft':
        case 'PageUp':
          goTo(pageIndex - 1);
          break;
        case 'ArrowRight':
        case 'PageDown':
          goTo(pageIndex + 1);
          break;
        case '+':
        case '=':
          zoomBy(1.25);
          break;
        case '-':
        case '_':
          zoomBy(1 / 1.25);
          break;
        case 'Home':
          goTo(0);
          break;
        case 'End':
          goTo(count - 1);
          break;
        default:
          return;
      }
      event.preventDefault();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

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

  /** Menus live in the desktop shell; the mobile one keeps its top bar and sheets. */
  function openFromMenu(): void {
    app.screen = 'home';
    // The home screen mounts on the next tick and then listens for this.
    setTimeout(() => window.dispatchEvent(new CustomEvent('ofdbox:open')), 80);
  }

  async function quitApp(): Promise<void> {
    if (isTauri()) {
      const { getCurrentWindow } = await import('@tauri-apps/api/window');
      await getCurrentWindow().close();
      return;
    }
    window.close();
  }

  const menus = $derived<Menu[]>([
    {
      label: '文件',
      items: [
        { label: '打开…', shortcut: 'Ctrl+O', action: openFromMenu },
        { label: '返回首页', separated: true, action: closeReader },
        {
          label: '关闭文档',
          action: () => {
            void port.close();
            app.screen = 'home';
          }
        },
        { label: '退出', shortcut: 'Alt+F4', separated: true, action: () => void quitApp() }
      ]
    },
    {
      label: '视图',
      items: [
        {
          label: '双页',
          checked: reader.spread,
          action: () => (reader.spread = !reader.spread)
        },
        {
          label: '连续滚动',
          checked: reader.continuous,
          action: () => (reader.continuous = !reader.continuous)
        },
        {
          label: '自适应宽度',
          separated: true,
          action: () => {
            reader.fitMode = true;
            zoomTo(fitWidthZoom(viewport.w, doc?.pageSizesMm ?? []));
          }
        },
        {
          label: '适合页面',
          action: () => {
            reader.fitMode = false;
            zoomTo(fitPageZoom(viewport, doc?.pageSizesMm ?? []));
          }
        },
        {
          label: '实际大小',
          shortcut: '100%',
          action: () => {
            reader.fitMode = false;
            zoomTo(1);
          }
        },
        { label: '放大', shortcut: '+', action: () => zoomBy(1.25) },
        { label: '缩小', shortcut: '-', action: () => zoomBy(1 / 1.25) },
        {
          label: '夜间模式',
          checked: app.theme === 'dark',
          separated: true,
          action: () => toggleTheme()
        },
        {
          label: '显示侧栏',
          checked: !app.railHidden,
          action: () => (app.railHidden = !app.railHidden)
        }
      ]
    },
    {
      label: '帮助',
      items: [
        {
          label: '快捷键',
          action: () =>
            showToast('←/→ 翻页 · +/- 缩放 · Home/End 首末页 · Esc 关闭菜单')
        },
        { label: '关于', action: () => showToast('OFDBox Reader 0.1.0 · folio 渲染引擎') }
      ]
    }
  ]);

  /** Keep the platform from page-zooming under a two-finger gesture. */
  function blockNativePinch(node: HTMLElement) {
    const handler = (event: TouchEvent) => {
      if (event.touches.length > 1) event.preventDefault();
    };
    node.addEventListener('touchmove', handler, { passive: false });
    return {
      destroy() {
        node.removeEventListener('touchmove', handler);
      }
    };
  }
</script>

{#snippet stageView()}
  <main
    class="stage"
    class:pannable={canPan}
    class:dragging
    bind:this={stage}
    use:blockNativePinch
    onscroll={handleScroll}
    onpointerdown={onStagePointerDown}
    onpointermove={onStagePointerMove}
    onpointerup={endPointer}
    onpointercancel={endPointer}
  >
    <div
      class="content"
      style="width:{layout.totalWidth}px;height:{layout.totalHeight}px;transform:{pinching
        ? `scale(${previewScale})`
        : 'none'};transform-origin:{pinching
        ? `${pinchFocus.x * pinchStartZoom}px ${pinchFocus.y * pinchStartZoom}px`
        : '0 0'}"
    >
      {#each mounted as page (page.page)}
        <div
          class="page"
          style="left:{page.x}px;top:{page.y}px;width:{page.w}px;height:{page.h}px"
        >
          {#each page.slots as slot (keyId(slot.key))}
            <canvas
              use:tileCanvas={slot}
              class="tile"
              style="left:{slot.x}px;top:{slot.y}px;width:{slot.w}px;height:{slot.h}px"
            ></canvas>
          {/each}
        </div>
      {/each}
    </div>
  </main>
{/snippet}

{#if shell === 'desktop'}
  <div class="desktop">
    <MenuBar {menus} />
    <div class="desktop-body">
      {#if !app.railHidden}
        <aside class="rail">
          <div class="rail-head">
            <button class="rail-back" onclick={closeReader} aria-label="返回">←</button>
            <span class="rail-title" title={doc?.name ?? ''}
              >{doc?.name ?? strings.appName}</span
            >
            <button
              class="rail-back"
              class:active={railSearch}
              onclick={() => (railSearch = !railSearch)}
              aria-label="搜索">⌕</button
            >
          </div>
          <div class="rail-body">
            {#if railSearch}
              <SearchPanel {port} onBack={() => (railSearch = false)} onPick={goTo} />
            {:else}
              <BrowsePanel {port} current={pageIndex} onPick={goTo} />
            {/if}
          </div>
        </aside>
      {/if}

      <section class="desk-main">
      <header class="desk-bar">
        <span class="desk-name" title={doc?.name ?? ''}>{doc?.name ?? strings.appName}</span>
        <div class="desk-tools">
          <button
            class:on={!app.railHidden}
            onclick={() => (app.railHidden = !app.railHidden)}
            title="显示或隐藏侧栏">面板</button
          >
          <span class="sep"></span>
          <button onclick={() => goTo(pageIndex - 1)} disabled={pageIndex <= 0}>上一页</button>
          <span class="desk-page">{pageIndex + 1} / {count}</span>
          <button onclick={() => goTo(pageIndex + 1)} disabled={pageIndex >= count - 1}>
            下一页
          </button>
          <span class="sep"></span>
          <button onclick={() => zoomBy(1 / 1.25)} aria-label="缩小">−</button>
          <span class="desk-zoom">{Math.round(zoom * 100)}%</span>
          <button onclick={() => zoomBy(1.25)} aria-label="放大">+</button>
          <button
            onclick={() => {
              reader.fitMode = true;
              zoomTo(
                reader.spread && reader.continuous
                  ? fitSpreadZoom(viewport.w, doc?.pageSizesMm ?? [])
                  : fitWidthZoom(viewport.w, doc?.pageSizesMm ?? [])
              );
            }}>自适应宽度</button
          >
          <button
            onclick={() => {
              reader.fitMode = false;
              zoomTo(fitPageZoom(viewport, doc?.pageSizesMm ?? []));
            }}>适合页面</button
          >
          <button
            onclick={() => {
              reader.fitMode = false;
              zoomTo(1);
            }}>实际大小</button
          >
          <span class="sep"></span>
          <button class:on={reader.spread} onclick={() => (reader.spread = !reader.spread)}>
            双页
          </button>
          <button onclick={() => (reader.continuous = !reader.continuous)}>
            {reader.continuous ? '连续滚动' : '单页'}
          </button>
          <button onclick={toggleTheme}>{app.theme === 'dark' ? '日间' : '夜间'}</button>
        </div>
      </header>
      {@render stageView()}
      <footer class="desk-status">
        <span>第 {pageIndex + 1} 页 / 共 {count} 页</span>
        <span>{Math.round(progress * 100)}%</span>
      </footer>
    </section>
    </div>
  </div>
{:else}
  <TopBar
    title={doc?.name ?? strings.appName}
    onBack={closeReader}
    onSearch={() => (app.sheet = 'search')}
    onMore={() => (app.sheet = 'more')}
  />
  <div class="hairline"></div>
  {@render stageView()}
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
{/if}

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
  /* ---------------------------------------------------------------- desktop shell */

  .desktop {
    display: flex;
    flex: 1 1 auto;
    flex-direction: column;
    min-height: 0;
  }

  .desktop-body {
    display: flex;
    flex: 1 1 auto;
    min-height: 0;
  }

  .rail {
    display: flex;
    flex-direction: column;
    width: 300px;
    min-width: 260px;
    max-width: 340px;
    border-right: 1px solid var(--border);
    background: var(--surface);
  }

  .rail-head {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 52px;
    padding: 0 12px;
    border-bottom: 1px solid var(--border);
  }

  .rail-back {
    width: 32px;
    height: 32px;
    border-radius: 9px;
    font-size: 16px;
    color: var(--muted);
  }

  .rail-back:hover,
  .rail-back.active {
    background: var(--hover);
    color: var(--ink);
  }

  .rail-title {
    overflow: hidden;
    font-size: 13px;
    font-weight: 600;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .rail-body {
    flex: 1 1 auto;
    min-height: 0;
    overflow: hidden;
  }

  .desk-main {
    display: flex;
    flex: 1 1 auto;
    flex-direction: column;
    min-width: 0;
    background: var(--stage);
  }

  .desk-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    height: 52px;
    padding: 0 16px;
    border-bottom: 1px solid var(--border);
    background: var(--surface);
  }

  .desk-name {
    overflow: hidden;
    font-size: 13px;
    font-weight: 600;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .desk-tools {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--muted);
  }

  .desk-tools button {
    height: 28px;
    padding: 0 10px;
    border-radius: 8px;
    font-size: 12px;
    color: var(--ink);
  }

  .desk-tools button:hover:not(:disabled) {
    background: var(--hover);
  }

  .desk-tools button:disabled {
    opacity: 0.4;
    cursor: default;
  }

  .desk-tools button.on {
    background: var(--brand-soft);
    color: var(--brand);
    font-weight: 600;
  }

  .desk-page,
  .desk-zoom {
    min-width: 56px;
    font-variant-numeric: tabular-nums;
    text-align: center;
    color: var(--muted-2);
  }

  .desk-tools .sep {
    width: 1px;
    height: 18px;
    margin: 0 4px;
    background: var(--border);
  }

  .desk-status {
    display: flex;
    align-items: center;
    justify-content: space-between;
    height: 28px;
    padding: 0 16px;
    border-top: 1px solid var(--border);
    font-size: 11px;
    color: var(--muted-2);
    background: var(--surface);
  }

  .stage {
    position: relative;
    flex: 1 1 auto;
    overflow: auto;
    background: var(--stage);
    /* Both axes: a zoomed-in page must pan horizontally as well as vertically. */
    touch-action: pan-x pan-y;
    -webkit-overflow-scrolling: touch;
    overscroll-behavior: contain;
    scrollbar-width: thin;
    scrollbar-color: var(--border-2) transparent;
  }

  .stage.pannable {
    cursor: grab;
  }

  .stage.dragging {
    cursor: grabbing;
    user-select: none;
  }

  /* Visible scrollbars on pointer devices; touch keeps the overlay behaviour. */
  @media (hover: hover) {
    .stage::-webkit-scrollbar {
      width: 10px;
      height: 10px;
    }

    .stage::-webkit-scrollbar-track {
      background: transparent;
    }

    .stage::-webkit-scrollbar-thumb {
      background: var(--border-2);
      border: 2px solid transparent;
      border-radius: 999px;
      background-clip: content-box;
    }

    .stage::-webkit-scrollbar-thumb:hover {
      background: var(--muted-2);
      background-clip: content-box;
    }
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
