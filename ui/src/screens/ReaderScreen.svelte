<script lang="ts">
  import { onDestroy, tick, untrack } from 'svelte';
  import TopBar from '../components/TopBar.svelte';
  import TitleBar from '../components/TitleBar.svelte';
  import Icon from '../lib/Icon.svelte';
  import PagePill from '../components/PagePill.svelte';
  import Sheet from '../components/Sheet.svelte';
  import Drawer from '../components/Drawer.svelte';
  import BrowsePanel from '../panels/BrowsePanel.svelte';
  import SearchPanel from '../panels/SearchPanel.svelte';
  import MorePanel from '../panels/MorePanel.svelte';
  import DocInfoPanel from '../panels/DocInfoPanel.svelte';
  import Dialog from '../components/Dialog.svelte';
  import RenderSettingsDialog from '../panels/RenderSettingsDialog.svelte';
  import type { MoreAction } from '../lib/more-actions';
  import { isTauri } from '../lib/engine-select';
  import { uiLog } from '../lib/ui-log';
  import { copyText } from '../lib/clipboard';
  import { tileMode } from '../lib/tile-mode';
  import SettingsPanel from '../panels/SettingsPanel.svelte';
  import {
    app,
    isBookmarked,
    presentationBridge,
    reader,
    settings,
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
    tileRect,
    tileWindowForViewport,
    TILE_PX
  } from '../lib/geometry';
  import type { PageLayout } from '../lib/geometry';
  import type {
  ReaderPort,
  SelectionResult,
  TextPosition,
  TileKey,
  TileSlot
} from '../lib/port';
  import { ensureCjkFonts } from '../lib/fonts';

  interface Props {
    port: ReaderPort;
    /** `desktop` renders the sidebar/toolbar shell; `mobile` keeps the phone chrome. */
    shell?: 'mobile' | 'desktop';
  }

  const { port, shell = 'mobile' }: Props = $props();

  /**
   * Raster density for the page.
   *
   * This has to follow the screen: capping it below the device ratio (it used to be 2) left a
   * 3.5x phone rendering the document at 57% of its pixels, which shows up as soft text and
   * aliased lines - most visibly right after a zoom, when the pre-zoom picture is stretched.
   * Only the tiles on screen matter, so the visible tile count does not grow with this.
   */
  const dpr = Math.max(1, Math.min(4, window.devicePixelRatio || 1));

  /**
   * How tiles are drawn: an `<img>` pointed at the tile URL, or a canvas painted from a
   * decoded PNG.
   *
   * The choice is a setting (see `lib/tile-mode`); `?tiles=img|canvas` overrides it for one
   * session. Only shells that can serve a tile URL take part.
   */
  const forcedTileMode = untrack(() =>
    new URLSearchParams(window.location.search).get('tiles')
  );
  const imgTiles = $derived(
    Boolean(port.tileUrl) && (forcedTileMode ? forcedTileMode === 'img' : $tileMode === 'img')
  );
  /** Bumped when every tile URL has to be re-requested (a stale generation answered 204). */
  let tileGeneration = $state(0);
  const imgRetries = new Map<string, number>();

  /** URL of one tile; reads the generation so the attributes re-render when it changes. */
  function imgTileUrl(key: TileKey): string {
    void tileGeneration;
    return port.tileUrl ? port.tileUrl(key) : '';
  }

  /**
   * A 204 (stale generation) reaches an image element only as an error, so refresh the
   * generation and let the URLs re-render, but not more than a few times per tile.
   */
  async function retryImgTile(key: TileKey): Promise<void> {
    const id = keyId(key);
    const attempts = (imgRetries.get(id) ?? 0) + 1;
    imgRetries.set(id, attempts);
    if (attempts > 3) return;
    if (port.refreshGeneration) await port.refreshGeneration();
    tileGeneration += 1;
  }

  /**
   * Tiles mounted beyond the viewport, in CSS px, so scrolling does not show holes.
   *
   * Keep this smaller than one tile: on a phone the old 100 px margin plus a second
   * full-tile border requested roughly four times the visible tile window on every zoom.
   */
  const TILE_MARGIN = 64;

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
  /** Mobile: top bar and page pill are on-demand chrome, hidden while reading. */
  let chromeVisible = $state(false);
  /** Mobile immersive mode: transient page badge shown briefly after a page change. */
  let pageToast = $state<{ page: number; count: number } | null>(null);
  let pageToastTimer: number | undefined;
  /** Count shown next to the attachments row in the mobile more sheet. */
  let attachmentCount = $state<number | null>(null);
  let mounted: PageTiles[] = [];
  /** Desktop rail: whether the search tab is showing instead of the outline/thumbnails. */
  let railSearch = $state(false);
  /** Desktop toolbar: hand tool pans instead of the default pointer. */
  let handTool = $state(false);
  /** Desktop toolbar: the zoom preset dropdown. */
  let zoomMenu = $state(false);
  /** Desktop toolbar: the presentation split-button menu. */
  let presentMenu = $state(false);

  /** Presentation mode: a full-window, single-page slideshow for any page-based document. */
  let presenting = $state(false);
  let presentationHud = $state(false);
  let presentationHint = $state(false);
  let presentationToast = $state<string | null>(null);
  interface PresentationSnapshot {
    fit: 'width' | 'page' | 'custom';
    zoom: number;
    continuous: boolean;
    railHidden: boolean;
    railSearch: boolean;
    chromeVisible: boolean;
    handTool: boolean;
  }
  let presentationSnapshot: PresentationSnapshot | null = null;
  let presentationHudTimer: number | undefined;
  let presentationToastTimer: number | undefined;
  let presentationPointerStart: { id: number; x: number; y: number } | null = null;
  let presentationSwipedAt = 0;
  let presentationWheelAt = 0;
  let presentationOwnsFullscreen = false;
  let presentationWakeLock: { release: () => Promise<void> } | null = null;
  let presentationHistoryPushed = false;
  let presentationDestroyed = false;
  /** Text selection state (desktop pointer tool). */
  let selection = $state<SelectionResult | null>(null);
  let selectionAnchor: TextPosition | null = null;
  let selecting = false;
  let selectionToolbar = $state<{ x: number; y: number } | null>(null);
  /** Real rasterizer behind the engine; the toolbar chip must not claim GPU blindly. */
  const initialEngineKind = untrack(
    (): 'cpu' | 'gpu' | 'wasm' | 'mock' =>
      port.kind === 'mock' ? 'mock' : port.kind === 'wasm' ? 'wasm' : 'cpu'
  );
  let engineKind = $state<'cpu' | 'gpu' | 'wasm' | 'mock'>(initialEngineKind);
  const engineBadge = $derived(
    engineKind === 'gpu' ? 'GPU' : engineKind === 'wasm' ? 'WASM' : engineKind === 'mock' ? 'MOCK' : 'CPU'
  );

  /** Ask the engine which rasterizer it actually uses (the toolbar chip shows it). */
  function refreshEngineKind(): void {
    const query = port.renderOptions;
    if (!query) return;
    void query
      .call(port)
      .then((options) => {
        engineKind = options.backend === 'gpu' ? 'gpu' : 'cpu';
      })
      .catch(() => {
        /* keep the previous label */
      });
  }

  $effect(() => {
    void reader.reloadToken;
    void settings.backend;
    refreshEngineKind();
  });

  // The mobile more sheet shows how many files are embedded in the current document.
  $effect(() => {
    const currentDoc = reader.doc;
    void reader.reloadToken;
    let alive = true;
    attachmentCount = null;
    if (currentDoc) {
      port
        .attachments()
        .then((items) => {
          if (alive) attachmentCount = items.length;
        })
        .catch(() => {
          if (alive) attachmentCount = null;
        });
    }
    return () => {
      alive = false;
    };
  });

  const doc = $derived(reader.doc);
  const count = $derived(doc?.pageCount ?? 0);
  const pageIndex = $derived(count > 0 ? Math.min(reader.page, count - 1) : 0);
  const zoom = $derived(reader.zoom);

  // Continuous mode lays out every page; single-page mode only the current one. The desktop
  // shell can pair pages into spreads, which keeps the same column semantics. Presentation is
  // always one page, vertically centred on a fixed full-window stage.
  const layout = $derived.by(() => {
    if (presenting) {
      const single = pageLayouts(doc?.pageSizesMm ?? [], zoom, dpr, viewport.w, pageIndex);
      const pages = single.pages.map((page) => ({
        ...page,
        y: Math.max(0, (viewport.h - page.h) / 2)
      }));
      return {
        ...single,
        pages,
        totalHeight: Math.max(viewport.h, pages[0]?.h ?? 0)
      };
    }
    return shell === 'desktop' && reader.spread && reader.continuous
      ? spreadLayouts(doc?.pageSizesMm ?? [], zoom, dpr, viewport.w)
      : pageLayouts(
          doc?.pageSizesMm ?? [],
          zoom,
          dpr,
          viewport.w,
          reader.continuous ? undefined : pageIndex
        );
  });

  /** Panel header text for the desktop rail. */
  const panelTitle = $derived(
    railSearch
      ? strings.search
      : app.browseTab === 'thumbs'
        ? strings.pagesTitle
        : app.browseTab === 'outline'
          ? strings.outline
          : app.browseTab === 'attachments'
            ? strings.attachments
            : strings.bookmarks
  );

  /** "A4 210 × 297 mm" style label for the status bar. */
  function formatPageSize(size: [number, number] | undefined): string {
    if (!size) return '';
    const [width, height] = size;
    const label =
      Math.abs(width - 210) < 2 && Math.abs(height - 297) < 2
        ? 'A4'
        : Math.abs(width - 297) < 2 && Math.abs(height - 420) < 2
          ? 'A3'
          : `${Math.round(width)} × ${Math.round(height)} mm`;
    return label === 'A4' || label === 'A3'
      ? `${label} ${Math.round(width)} × ${Math.round(height)} mm`
      : label;
  }

  /** Icon rail selection: clicking the active entry collapses the panel. */
  function selectPanel(tab: 'thumbs' | 'outline' | 'attachments' | 'bookmarks'): void {
    if (!app.railHidden && !railSearch && app.browseTab === tab) {
      app.railHidden = true;
      return;
    }
    app.railHidden = false;
    railSearch = false;
    app.browseTab = tab;
  }

  /** Whether the document is larger than the viewport, i.e. dragging can pan it. */
  const canPan = $derived(
    layout.totalWidth > viewport.w + 1 || layout.totalHeight > viewport.h + 1
  );

  /** Mouse drag-to-pan (touch panning is handled by the scroll container itself). */
  let dragging = $state(false);
  let dragOrigin = { x: 0, y: 0, left: 0, top: 0 };

  // ---------------------------------------------------------------- tile cache

  const TILE_BUDGET_BYTES = 64 * 1024 * 1024;

  let generation = 0;
  /** First tiles of a document are logged once, so logcat shows where the time goes. */
  let loggedTiles = 0;
  /** Bumped whenever the content changes (new document, compaction); part of every tile key. */
  let docSeq = 0;
  const bitmaps = new Map<string, ImageBitmap>();
  const inflight = new Set<string>();
  /** Tile keys whose active-layer image elements have fired `load`. */
  const imgLoaded = new Set<string>();
  /** Tile work is deferred while a zoom transaction anchors and settles. */
  let zoomSyncDeferred = false;
  let zoomSettleTimer: number | undefined;
  let zoomActionSeq = 0;
  const ZOOM_SETTLE_MS = 90;
  /** Settled promises of in-flight tile requests, so callers can await a prefetch. */
  const inflightPromises = new Map<string, Promise<void>>();
  /** Bumped by every jump so a slow prefetch cannot scroll to a stale page. */
  let jumpToken = 0;
  const canvases = new Map<string, HTMLCanvasElement>();

  const keyId = (key: TileKey): string =>
    `${docSeq}/${key.page}/${key.dpi}/${key.col}/${key.row}`;

  function dropBitmaps(): void {
    generation += 1;
    docSeq += 1;
    for (const bitmap of bitmaps.values()) bitmap.close();
    bitmaps.clear();
    inflight.clear();
    inflightPromises.clear();
    // Layers belong to the document that was rendered when they were captured.
    cancelZoomSync();
    firstPaint = false;
    // The cover lifts when the layer has had time to paint. That clock only started on a zoom,
    // so a freshly opened document kept the cover on screen for good - a blank page under the
    // toolbar whenever the tiles are images (the native shells).
    layerStartedAt = Date.now();
    imgLoaded.clear();
    const fresh = ++layerSeq;
    layers = [{ id: fresh, zoom: reader.zoom }];
    layerPages = { [fresh]: [] };
    activeLayer = fresh;
    scheduleImageLayerRelease(fresh);
    touchLayers();
    // Canvases are reused across documents when the tile key is identical (same page and DPI),
    // so wipe their pixels and forget them; the next sync re-registers and repaints them.
    for (const canvas of canvases.values()) {
      const ctx = canvas.getContext('2d');
      if (ctx) ctx.clearRect(0, 0, canvas.width, canvas.height);
    }
    canvases.clear();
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

  /** Every canvas showing this tile; two zoom layers can hold the same tile key. */
  function canvasesFor(key: TileKey): HTMLCanvasElement[] {
    const suffix = `/${keyId(key)}`;
    const found: HTMLCanvasElement[] = [];
    for (const [id, canvas] of canvases) {
      if (id.endsWith(suffix)) found.push(canvas);
    }
    return found;
  }

  function drawTile(canvas: HTMLCanvasElement, bitmap: ImageBitmap): void {
    if (canvas.width !== bitmap.width) canvas.width = bitmap.width;
    if (canvas.height !== bitmap.height) canvas.height = bitmap.height;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    ctx.drawImage(bitmap, 0, 0);
  }

  /**
   * How many tile requests may be in flight at once.
   *
   * Every response is copied into a Java byte array before the WebView sees it, and the app
   * heap is capped at 256 MB, so asking for a whole screen of 1 MB tiles at once used to run
   * the process out of memory.
   */
  const TILE_CONCURRENCY = 6;
  let tileSlots = TILE_CONCURRENCY;
  const tileWaiters: (() => void)[] = [];
  /** Keys the viewport wants right now; a queued request for anything else is dropped. */
  let wantedKeys = new Set<string>();

  async function acquireTileSlot(): Promise<void> {
    if (tileSlots > 0) {
      tileSlots -= 1;
      return;
    }
    await new Promise<void>((resolve) => tileWaiters.push(resolve));
  }

  function releaseTileSlot(): void {
    const next = tileWaiters.shift();
    if (next) next();
    else tileSlots += 1;
  }

  function requestTile(key: TileKey): Promise<void> {
    const id = keyId(key);
    const pending = inflightPromises.get(id);
    if (pending) return pending;
    if (bitmaps.has(id) || inflight.has(id)) return Promise.resolve();
    inflight.add(id);
    const at = generation;
    const started = performance.now();
    // A failed request used to leave the tile blank with no retry, which is exactly what a
    // first page looked like while the shell was still warming up.
    const promise = (async () => {
      for (let attempt = 0; attempt < 3; attempt += 1) {
        try {
          await acquireTileSlot();
          // A zoom that happened while this request waited makes it worthless: fetching it
          // would only delay the tiles the reader is now looking at.
          if (!wantedKeys.has(id)) {
            releaseTileSlot();
            inflight.delete(id);
            return;
          }
          const bitmap = await port.tile(key).finally(() => releaseTileSlot());
          inflight.delete(id);
          if (at !== generation) {
            bitmap.close();
            return;
          }
          bitmaps.set(id, bitmap);
          for (const canvas of canvasesFor(key)) drawTile(canvas, bitmap);
          trimBitmaps();
          releaseLayers();

          if (loggedTiles < 40) {
            loggedTiles += 1;
            uiLog(
              `tile ${key.page}/${key.dpi}/${key.col}/${key.row} ${Math.round(performance.now() - started)}ms`
            );
          }
          return;
        } catch (error) {
          if (attempt === 2) {
            inflight.delete(id);
            uiLog(
              `tile ${key.page}/${key.dpi}/${key.col}/${key.row} failed after ${Math.round(performance.now() - started)}ms: ${String(error)}`
            );
            return;
          }
          await new Promise((resolve) => setTimeout(resolve, 150 * (attempt + 1)));
        }
      }
    })().finally(() => {
      inflightPromises.delete(id);
    });
    inflightPromises.set(id, promise);
    return promise;
  }

  /**
   * Load the tiles a page shows at its top before jumping there.
   *
   * Scrolling first would paint blank canvases until the engine answers; loading first lets the
   * canvases paint from the cache as soon as they mount. The wait is bounded, so a slow page
   * still scrolls.
   */
  async function prefetchPageTop(slot: PageLayout): Promise<void> {
    const { cols, rows } = tileGrid(slot.device);
    const budget = viewport.h + 200;
    const maxCol = Math.min(cols - 1, Math.ceil(viewport.w / (TILE_PX / dpr)) + 1);
    const jobs: Promise<void>[] = [];
    for (let row = 0; row < rows; row += 1) {
      if (tileRect(slot.device, dpr, 0, row).y > budget) break;
      for (let col = 0; col <= maxCol; col += 1) {
        if (!imgTiles) jobs.push(requestTile({ page: slot.page, dpi: slot.dpi, col, row }));
      }
    }
    if (jobs.length === 0) return;
    await Promise.race([
      Promise.allSettled(jobs),
      new Promise((resolve) => setTimeout(resolve, 220))
    ]);
  }

  /**
   * Svelte action: bind a tile canvas to the cache entry of its slot.
   *
   * Actions run once on mount, but a new document reuses the same canvas element when the tile
   * key matches (same page, DPI and tile index), so the slot change has to be handled by
   * `update` — otherwise the canvas keeps the previous document's pixels.
   */
  function tileCanvas(canvas: HTMLCanvasElement, initial: { slot: TileSlot; layer: number }) {
    let id = `${initial.layer}/${keyId(initial.slot.key)}`;

    const attach = (input: { slot: TileSlot; layer: number }) => {
      const nextId = `${input.layer}/${keyId(input.slot.key)}`;
      if (nextId !== id) {
        canvases.delete(id);
        id = nextId;
        const ctx = canvas.getContext('2d');
        if (ctx) ctx.clearRect(0, 0, canvas.width, canvas.height);
      }
      canvases.set(id, canvas);
      const bitmap = findBitmap(input.slot.key);
      if (bitmap) drawTile(canvas, bitmap);
      if (!bitmaps.has(keyId(input.slot.key))) requestTile(input.slot.key);
      // The bitmap may have arrived before this canvas existed; with it painted the layer can
      // finally replace the previous one.
      releaseLayers();
    };

    attach(initial);
    return {
      update: attach,
      destroy() {
        canvases.delete(id);
      }
    };
  }

  /**
   * Exact bitmap for this tile, or undefined while it renders.
   *
   * A bitmap from another DPI bucket must not be substituted: the tile grid changes with the
   * DPI, so the same column and row cover a different rectangle and the canvas would show a
   * distorted piece of the page. The thumbnail layer below covers the wait instead.
   */
  function findBitmap(key: TileKey): ImageBitmap | undefined {
    return bitmaps.get(keyId(key));
  }

  interface TileLayerView {
    id: number;
    zoom: number;
  }

  let layerSeq = 1;
  let activeLayer = $state(0);
  /**
   * One layer per zoom, newest last.
   *
   * A zoom re-keys every tile, so the new zoom renders into a fresh layer while the previous
   * one keeps its own canvases - the very pixels that were on screen a moment ago, mapped onto
   * the new page box. Nothing is copied or resampled, and the old layer goes away only once
   * the new one has painted the tiles the reader can see.
   *
   * Plain data plus a version counter, deliberately: writing a $state proxy from the sync
   * path made the effect that calls it re-run forever.
   */
  /** `?layers=single` keeps only the newest layer, to compare against the swap. */
  const useLayers =
    new URLSearchParams(window.location.search).get('layers') !== 'single';
  /** False until the first layer has painted: the stage is covered until then. */
  let firstPaint = $state(false);
  let layers: TileLayerView[] = [{ id: 0, zoom: 1 }];
  let layersVersion = $state(0);
  /** Pages per layer. Reactive, because that is what the template iterates. */
  let layerPages = $state<Record<number, PageTiles[]>>({ 0: [] });

  /** The layers, subscribed through the version counter. */
  function layersSnapshot(): TileLayerView[] {
    void layersVersion;
    return layers;
  }

  function touchLayers(): void {
    // untrack: the sync runs inside an effect, and reading the counter there would make the
    // effect depend on the value it just wrote.
    untrack(() => {
      layersVersion += 1;
    });
  }

  /** Starts a layer for the zoom about to be applied, keeping the current one on screen. */
  let layerStartedAt = 0;

  /** Give image layers a grace release even when no tile finishes loading. */
  function scheduleImageLayerRelease(id: number): void {
    if (!imgTiles) return;
    window.setTimeout(() => {
      if (activeLayer === id) releaseLayers();
    }, 1600);
  }

  function startLayer(nextZoom: number): void {
    const id = ++layerSeq;
    layerStartedAt = Date.now();
    imgLoaded.clear();
    if (!useLayers) {
      layers = [{ id, zoom: nextZoom }];
      layerPages = { [id]: [] };
      activeLayer = id;
      scheduleImageLayerRelease(id);
      touchLayers();
      return;
    }
    layers.push({ id, zoom: nextZoom });
    layerPages[id] = [];
    activeLayer = id;
    // The visible layer and the one being painted are enough. During a rapid zoom burst the
    // last layer may still be empty while tile requests are deferred; retain the newest layer
    // that actually has tiles instead of pruning the visible picture away.
    if (layers.length > 2) {
      const previous = layers
        .slice(0, -1)
        .reverse()
        .find((candidate) => (layerPages[candidate.id]?.length ?? 0) > 0);
      layers = previous ? [previous, layers[layers.length - 1]] : layers.slice(-2);
    }
    touchLayers();
    scheduleImageLayerRelease(id);
    // A layer that never finishes must not pin the old picture forever.
    const watchdog = id;
    window.setTimeout(() => {
      if (activeLayer !== watchdog || layers.length <= 1) return;
      layers = layers.filter((candidate) => candidate.id === activeLayer);
      touchLayers();
      uiLog(`layer ${watchdog} dropped by timeout`);
    }, 8000);
  }

  /** Whether the tiles the reader can see are painted for the active layer. */
  function layerPainted(): boolean {
    if (layerStartedAt === 0) return false;
    if (imgTiles && Date.now() - layerStartedAt > 1500) return true;
    const pages = layerPages[activeLayer] ?? [];
    const el = stage;
    if (!el || pages.length === 0) return false;
    const top = el.scrollTop;
    const bottom = top + (el.clientHeight || viewport.h);
    return pages.every((page) => {
      const visible = page.slots.filter((slot) => {
        const y = page.y + slot.y;
        return y + slot.h > top && y < bottom;
      });
      if (visible.length === 0) return true;
      if (imgTiles) {
        return visible.every((slot) => imgLoaded.has(keyId(slot.key)));
      }
      // A cached bitmap is not enough: the canvas that shows it may not exist yet (the layer
      // renders one frame after the tiles arrive), and dropping the old layer then shows an
      // empty page for a frame.
      return visible.every(
        (slot) => bitmaps.has(keyId(slot.key)) && canvasesFor(slot.key).length > 0
      );
    });
  }

  /** Lifts the cover and drops the older layers once the active one is painted. */
  function releaseLayers(): void {
    if (!layerPainted()) return;
    if (!firstPaint) {
      firstPaint = true;
      checkMissingFonts();
    }
    if (layers.length <= 1) return;
    layers = layers.filter((candidate) => candidate.id === activeLayer);
    touchLayers();
    uiLog(`layer ${activeLayer} ready, older layers dropped`);
  }

  /** Polls the missing-font list once a page is on screen, where the diagnostics exist. */
  let missingFonts = $state<string[]>([]);
  let fontBusy = $state(false);

  async function checkMissingFonts(): Promise<void> {
    if (!port.missingFonts) return;
    try {
      missingFonts = await port.missingFonts();
    } catch {
      // Diagnostics are best effort.
    }
  }

  /** Registers the bundled faces for a document whose pages reported missing fonts. */
  async function loadMissingFonts(): Promise<void> {
    if (fontBusy || !port.applyFonts) return;
    fontBusy = true;
    try {
      // Registers the faces on the open document; the engine bumps its generation, so the
      // pages have to be fetched again.
      await ensureCjkFonts(port, () => {});
      missingFonts = [];
      reader.reloadToken += 1;
    } catch (error) {
      uiLog(`font load failed: ${String(error)}`);
    } finally {
      fontBusy = false;
    }
  }

  // ------------------------------------------------------------------- layout

  function syncTiles(): void {
    if (zoomSyncDeferred) return;
    if (!doc) {
      mounted = [];
      layerPages[activeLayer] = [];
      return;
    }
    const el = stage;
    const scrollX = el ? el.scrollLeft : 0;
    const scrollY = el ? el.scrollTop : 0;

    const pages: PageTiles[] = [];
    const wanted = new Set<string>();
    const orderedSlots: TileSlot[] = [];
    for (const page of layout.pages) {
      // Only the tiles the viewport (plus a small scroll margin) covers. The helper bounds
      // the window exactly once; the old extra full-tile border on every side asked for
      // hundreds of off-screen tiles during a zoom.
      const window = tileWindowForViewport(
        page,
        { left: scrollX, top: scrollY },
        viewport,
        dpr,
        TILE_MARGIN
      );
      if (!window) continue;
      const { firstRow, lastRow, firstCol, lastCol } = window;
      const centre = scrollY + viewport.h / 2;
      const slots: TileSlot[] = [];
      for (let row = firstRow; row <= lastRow; row += 1) {
        for (let col = firstCol; col <= lastCol; col += 1) {
          const rect = tileRect(page.device, dpr, col, row);
          const tileTop = page.y + rect.y;
          const onScreen = tileTop + rect.h > scrollY && tileTop < scrollY + viewport.h;
          slots.push({
            key: { page: page.page, dpi: page.dpi, col, row },
            ...rect,
            priority: onScreen ? 0 : 1,
            distance: Math.abs(tileTop + rect.h / 2 - centre)
          });
        }
      }
      if (slots.length === 0) continue;
      pages.push({ page: page.page, x: page.x, y: page.y, w: page.w, h: page.h, slots });
      for (const slot of slots) {
        wanted.add(keyId(slot.key));
        orderedSlots.push(slot);
      }
    }
    mounted = pages;
    wantedKeys = wanted;
    const layer = layers.find((candidate) => candidate.id === activeLayer);
    if (layer) {
      layer.zoom = zoom;
      layerPages[activeLayer] = pages;
    }
    touchLayers();
    if (!imgTiles) {
      // Request order is what the concurrency queue and the shell see, so ask for the
      // visible tiles nearest the centre first; margin tiles can wait. wantedKeys is already
      // current, so a request queued behind a newer zoom can be dropped before it starts.
      orderedSlots.sort(
        (a, b) => (a.priority ?? 0) - (b.priority ?? 0) || (a.distance ?? 0) - (b.distance ?? 0)
      );
      for (const slot of orderedSlots) requestTile(slot.key);
      // Presentation advances one page at a time, so warm both neighbours after the visible
      // page's own tiles are queued. wantedKeys keeps those requests alive across the wait.
      if (presenting && doc) {
        const neighbours: TileKey[] = [];
        for (const target of [pageIndex - 1, pageIndex + 1]) {
          if (target < 0 || target >= count) continue;
          const slot = pageLayouts(doc.pageSizesMm, zoom, dpr, viewport.w, target).pages[0];
          if (!slot) continue;
          const { cols, rows } = tileGrid(slot.device);
          for (let row = 0; row < rows; row += 1) {
            for (let col = 0; col < cols; col += 1) {
              const key: TileKey = { page: target, dpi: slot.dpi, col, row };
              wantedKeys.add(keyId(key));
              neighbours.push(key);
            }
          }
        }
        for (const key of neighbours) requestTile(key);
      }
    }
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
  let lastReload = 0;

  $effect(() => {
    void layout;
    void viewport.w;
    void viewport.h;
    void reader.reloadToken;
    // A new document invalidates every cached tile; a zoom only changes the DPI bucket, and
    // the old buckets stay cached so the canvases can show a scaled copy until the sharp
    // tiles arrive (no blank page while a pinch settles).
    if (lastDoc !== reader.doc || lastReload !== reader.reloadToken) {
      lastDoc = reader.doc;
      lastReload = reader.reloadToken;
      loggedTiles = 0;
      dropBitmaps();
    }
    syncTiles();
  });

  /** The tile mode is a setting: switching it rebuilds the pages with the other renderer. */
  let lastImgTiles = untrack(() => imgTiles);
  $effect(() => {
    if (imgTiles === lastImgTiles) return;
    lastImgTiles = imgTiles;
    dropBitmaps();
    scheduleSync();
  });

  $effect(() => {
    if (!doc || reader.fit === 'custom') return;
    reader.zoom =
      reader.fit === 'page'
        ? fitPageZoom(viewport, doc.pageSizesMm)
        : reader.spread && reader.continuous
          ? fitSpreadZoom(viewport.w, doc.pageSizesMm)
          : fitWidthZoom(viewport.w, doc.pageSizesMm);
  });

  // Each shell renders its own stage element. The web setting can switch shells while the
  // reader stays open, so follow the current element instead of the one present at mount;
  // otherwise the viewport stays stale and no page is ever mounted again.
  $effect(() => {
    const el = stage;
    if (!el) return;
    const measure = () => {
      const w = el.clientWidth;
      const h = el.clientHeight;
      // Rotation and shell swaps can report a transient zero size; keeping the previous
      // viewport lets the next measurement attach the tiles, while zero would hide every page.
      if (w > 0 && h > 0) viewport = { w, h };
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  });

  // A shell switch replaces the stage, which drops its scroll offset. Put the reader back on the
  // page it was showing once the new stage and its layout are in place.
  let lastShell = untrack(() => shell);
  $effect(() => {
    const current = shell;
    if (current === lastShell) return;
    lastShell = current;
    const target = pageIndex;
    requestAnimationFrame(() => {
      if (doc) goTo(target);
    });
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

  // ------------------------------------------------------------------ presentation

  const PRESENT_HUD_MS = 2600;

  /** Android's native immersive/screen-on bridge; absent in every other shell. */
  function nativePresentationBridge(): {
    setPresentationActive?: (active: boolean) => void;
  } | null {
    if (!isTauri() || shell !== 'mobile') return null;
    const bridge = (
      window as unknown as {
        OfdboxPresentation?: { setPresentationActive?: (active: boolean) => void };
      }
    ).OfdboxPresentation;
    return bridge && typeof bridge.setPresentationActive === 'function' ? bridge : null;
  }

  function presentationExitHook(): void {
    void exitPresentation();
  }

  presentationBridge.exit = presentationExitHook;

  function clearPresentationTimers(): void {
    if (presentationHudTimer !== undefined) {
      window.clearTimeout(presentationHudTimer);
      presentationHudTimer = undefined;
    }
    if (presentationToastTimer !== undefined) {
      window.clearTimeout(presentationToastTimer);
      presentationToastTimer = undefined;
    }
  }

  function hidePresentationHud(): void {
    if (presentationHudTimer !== undefined) {
      window.clearTimeout(presentationHudTimer);
      presentationHudTimer = undefined;
    }
    presentationHud = false;
    presentationHint = false;
  }

  function schedulePresentationHudHide(): void {
    if (presentationHudTimer !== undefined) window.clearTimeout(presentationHudTimer);
    presentationHudTimer = window.setTimeout(() => {
      presentationHudTimer = undefined;
      presentationHud = false;
      presentationHint = false;
    }, PRESENT_HUD_MS);
  }

  function showPresentationHud(initial = false): void {
    presentationHud = true;
    if (initial) presentationHint = true;
    schedulePresentationHudHide();
  }

  function togglePresentationHud(): void {
    if (presentationHud) hidePresentationHud();
    else showPresentationHud();
  }

  function flashPresentationToast(message: string): void {
    presentationToast = message;
    if (presentationToastTimer !== undefined) window.clearTimeout(presentationToastTimer);
    presentationToastTimer = window.setTimeout(() => {
      presentationToastTimer = undefined;
      presentationToast = null;
    }, 1300);
  }

  async function enterDesktopFullscreen(): Promise<void> {
    try {
      const { getCurrentWindow } = await import('@tauri-apps/api/window');
      const current = getCurrentWindow();
      if (await current.isFullscreen()) return;
      presentationOwnsFullscreen = true;
      await current.setFullscreen(true);
    } catch (error) {
      presentationOwnsFullscreen = false;
      console.warn('[reader] could not enter fullscreen for presentation', error);
    }
  }

  async function leaveOwnedDesktopFullscreen(): Promise<void> {
    if (!presentationOwnsFullscreen) return;
    presentationOwnsFullscreen = false;
    try {
      const { getCurrentWindow } = await import('@tauri-apps/api/window');
      await getCurrentWindow().setFullscreen(false);
    } catch (error) {
      console.warn('[reader] could not leave presentation fullscreen', error);
    }
  }

  function enterWebFullscreen(): void {
    if (document.fullscreenElement) return;
    const request = document.documentElement.requestFullscreen?.();
    if (!request) return;
    presentationOwnsFullscreen = true;
    void request
      .then(() => {
        // A fast exit before the request settled must not leave the browser fullscreen.
        if (!presenting && presentationOwnsFullscreen) {
          presentationOwnsFullscreen = false;
          void document.exitFullscreen().catch(() => {});
        }
      })
      .catch(() => {
        // The in-page presentation still works when browser fullscreen is refused.
        presentationOwnsFullscreen = false;
      });
  }

  function rememberPresentationHistory(): void {
    if (isTauri()) return;
    try {
      const current = history.state;
      const base =
        current && typeof current === 'object'
          ? { ...(current as Record<string, unknown>) }
          : {};
      history.pushState({ ...base, __ofdboxPresentation: true }, '');
      presentationHistoryPushed = true;
    } catch {
      presentationHistoryPushed = false;
    }
  }

  async function acquirePresentationWakeLock(): Promise<void> {
    if (nativePresentationBridge()) return;
    const wakeLock = (
      navigator as unknown as {
        wakeLock?: { request: (type: 'screen') => Promise<{ release: () => Promise<void> }> };
      }
    ).wakeLock;
    if (!wakeLock) return;
    try {
      presentationWakeLock = await wakeLock.request('screen');
    } catch {
      presentationWakeLock = null;
    }
  }

  function releasePresentationWakeLock(): void {
    const lock = presentationWakeLock;
    presentationWakeLock = null;
    if (lock) void lock.release().catch(() => {});
  }

  function enterPresentationPlatform(): void {
    const bridge = nativePresentationBridge();
    if (bridge) {
      bridge.setPresentationActive?.(true);
      return;
    }
    if (isTauri()) {
      void enterDesktopFullscreen();
    } else {
      enterWebFullscreen();
      rememberPresentationHistory();
    }
    void acquirePresentationWakeLock();
  }

  function leavePresentationPlatform(): void {
    const bridge = nativePresentationBridge();
    if (bridge) {
      bridge.setPresentationActive?.(false);
      releasePresentationWakeLock();
      return;
    }
    if (isTauri()) {
      void leaveOwnedDesktopFullscreen();
    } else {
      const owned = presentationOwnsFullscreen;
      presentationOwnsFullscreen = false;
      if (owned && document.fullscreenElement) {
        void document.exitFullscreen().catch(() => {});
      }
      if (presentationHistoryPushed) {
        presentationHistoryPushed = false;
        history.back();
      }
    }
    releasePresentationWakeLock();
  }

  function startPresentation(fromStart = false): void {
    if (!doc || count === 0 || presenting) return;
    presentationSnapshot = {
      fit: reader.fit,
      zoom: reader.zoom,
      continuous: reader.continuous,
      railHidden: app.railHidden,
      railSearch,
      chromeVisible,
      handTool
    };
    presentationBridge.active = true;
    presentationPointerStart = null;
    presentationToast = null;
    clearSelection();
    clearPageToast();
    app.sheet = null;
    zoomMenu = false;
    presentMenu = false;
    handTool = false;
    chromeVisible = false;
    reader.continuous = false;
    reader.fit = 'page';
    reader.page = fromStart ? 0 : pageIndex;
    presenting = true;
    presentationHud = false;
    showPresentationHud(true);
    enterPresentationPlatform();
  }

  async function exitPresentation(options: { restore?: boolean } = {}): Promise<void> {
    if (!presenting) return;
    const restore = options.restore !== false;
    const target = pageIndex;
    const snapshot = presentationSnapshot;
    presentationSnapshot = null;
    presenting = false;
    presentationBridge.active = false;
    presentationPointerStart = null;
    clearPresentationTimers();
    presentationHud = false;
    presentationHint = false;
    presentationToast = null;
    leavePresentationPlatform();
    clearSelection();
    if (!restore) return;
    if (snapshot) {
      reader.fit = snapshot.fit;
      reader.continuous = snapshot.continuous;
      reader.zoom = snapshot.zoom;
      app.railHidden = snapshot.railHidden;
      railSearch = snapshot.railSearch;
      chromeVisible = snapshot.chromeVisible;
      handTool = snapshot.handTool;
    }
    reader.page = target;
    await tick();
    if (presentationDestroyed || presenting) return;
    requestAnimationFrame(() => {
      if (!presentationDestroyed && !presenting && doc) goTo(target);
    });
  }

  function reportPresentationPosition(page: number): void {
    if (presentationHud) {
      schedulePresentationHudHide();
    } else {
      flashPresentationToast(`${page + 1} / ${count}`);
    }
  }

  function presentationMove(delta: number): void {
    if (!presenting || !doc) return;
    const target = pageIndex + delta;
    if (target < 0) {
      flashPresentationToast(strings.presentFirstPage);
      return;
    }
    if (target >= count) {
      flashPresentationToast(strings.presentLastPage);
      return;
    }
    goTo(target);
    reportPresentationPosition(target);
  }

  function presentationJump(target: number): void {
    if (!presenting || !doc || target < 0 || target >= count) return;
    goTo(target);
    reportPresentationPosition(target);
  }

  function onPresentationClick(event: MouseEvent): void {
    if (!presenting || event.button !== 0) return;
    const target = event.target as HTMLElement | null;
    if (target?.closest('[data-presentation-controls]')) return;
    if (performance.now() < presentationSwipedAt) return;
    if (shell !== 'mobile') {
      presentationMove(1);
      return;
    }
    const x = event.clientX / Math.max(1, window.innerWidth);
    if (x < 1 / 3) presentationMove(-1);
    else if (x > 2 / 3) presentationMove(1);
    else togglePresentationHud();
  }

  function onPresentationContextMenu(event: MouseEvent): void {
    if (!presenting) return;
    event.preventDefault();
    const target = event.target as HTMLElement | null;
    if (target?.closest('[data-presentation-controls]')) return;
    if (shell !== 'mobile') presentationMove(-1);
  }

  function onPresentationPointerDown(event: PointerEvent): void {
    if (!presenting || event.pointerType !== 'touch') return;
    const target = event.target as HTMLElement | null;
    if (target?.closest('[data-presentation-controls]')) return;
    presentationPointerStart = { id: event.pointerId, x: event.clientX, y: event.clientY };
  }

  function onPresentationPointerMove(event: PointerEvent): void {
    if (!presenting) return;
    if (event.pointerType === 'mouse') showPresentationHud();
  }

  function onPresentationPointerUp(event: PointerEvent): void {
    if (!presenting) return;
    const start = presentationPointerStart;
    if (!start || start.id !== event.pointerId) return;
    presentationPointerStart = null;
    const dx = event.clientX - start.x;
    const dy = event.clientY - start.y;
    if (Math.abs(dx) < 48 || Math.abs(dx) < Math.abs(dy) * 1.2) return;
    presentationSwipedAt = performance.now() + 450;
    presentationMove(dx < 0 ? 1 : -1);
  }

  function onPresentationPointerCancel(event: PointerEvent): void {
    if (presentationPointerStart?.id === event.pointerId) presentationPointerStart = null;
  }

  function onPresentationWheel(event: WheelEvent): void {
    if (!presenting) return;
    const now = performance.now();
    if (now - presentationWheelAt < 250) return;
    if (Math.abs(event.deltaY) < 4) return;
    presentationWheelAt = now;
    presentationMove(event.deltaY > 0 ? 1 : -1);
  }

  const PAGE_TOAST_MS = 1200;

  function clearPageToast(): void {
    if (pageToastTimer !== undefined) {
      window.clearTimeout(pageToastTimer);
      pageToastTimer = undefined;
    }
    pageToast = null;
  }

  /** Page number feedback for the immersive mobile state; the visible pill already shows it. */
  function showPageToast(page: number, total: number): void {
    if (presenting || shell !== 'mobile' || chromeVisible) return;
    pageToast = { page, count: total };
    if (pageToastTimer !== undefined) window.clearTimeout(pageToastTimer);
    pageToastTimer = window.setTimeout(() => {
      pageToast = null;
      pageToastTimer = undefined;
    }, PAGE_TOAST_MS);
  }

  /** Toggle the mobile top bar and bottom pill with a tap on the page. */
  function toggleChrome(): void {
    if (shell !== 'mobile') return;
    chromeVisible = !chromeVisible;
    if (chromeVisible) clearPageToast();
  }

  function onStageClick(event: MouseEvent): void {
    if (presenting || shell !== 'mobile') return;
    if (event.button !== 0) return;
    toggleChrome();
  }

  onDestroy(() => {
    presentationDestroyed = true;
    if (presenting) void exitPresentation({ restore: false });
    clearPresentationTimers();
    if (presentationBridge.exit === presentationExitHook) {
      presentationBridge.exit = null;
      presentationBridge.active = false;
    }
    clearPageToast();
    if (zoomSettleTimer !== undefined) window.clearTimeout(zoomSettleTimer);
  });

  function handleScroll(): void {
    if (reader.continuous) {
      const next = pageAtCentre(stage?.scrollTop ?? 0);
      if (next !== reader.page) {
        reader.page = next;
        showPageToast(next + 1, count);
      }
    }
    scheduleSync();
  }

  function goTo(page: number): void {
    if (!doc) return;
    const target = Math.max(0, Math.min(doc.pageCount - 1, page));
    const previous = pageIndex;
    reader.page = target;
    if (target !== previous) showPageToast(target + 1, count);
    if (!reader.continuous) {
      stage?.scrollTo({ top: 0, left: 0 });
      scheduleSync();
      return;
    }
    const slot = layout.pages.find((entry) => entry.page === target);
    if (!slot || !stage) {
      scheduleSync();
      return;
    }
    // Load the destination's first tiles first, so the scroll lands on painted canvases instead
    // of flashing a blank page. A token keeps rapid clicks from scrolling to stale targets.
    const top = Math.max(0, slot.y - 8);
    const token = ++jumpToken;
    void prefetchPageTop(slot).then(() => {
      if (token !== jumpToken) return;
      stage?.scrollTo({ top, left: stage.scrollLeft });
      scheduleSync();
    });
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
  function applyAnchor(anchor: ZoomAnchor, onApplied?: () => void): void {
    requestAnimationFrame(() => {
      const el = stage;
      const page = el ? layout.pages.find((entry) => entry.page === anchor.page) : undefined;
      if (el && page) {
        el.scrollLeft = Math.max(0, page.x + anchor.fx * page.w - anchor.viewX);
        el.scrollTop = Math.max(0, page.y + anchor.fy * page.h - anchor.viewY);
      }
      onApplied?.();
    });
  }

  /** Cancel a pending settle timer when the document or tile mode changes. */
  function cancelZoomSync(): void {
    if (zoomSettleTimer !== undefined) {
      window.clearTimeout(zoomSettleTimer);
      zoomSettleTimer = undefined;
    }
    zoomActionSeq += 1;
    zoomSyncDeferred = false;
  }

  function finishZoomSync(): void {
    if (!zoomSyncDeferred) return;
    zoomSyncDeferred = false;
    scheduleSync();
  }

  /**
   * Commit a zoom after its anchor has moved. Tile requests are suppressed until the anchor
   * scroll is applied, and rapid stepped zooms settle before mounting a grid for the final DPI.
   */
  function startZoom(targetZoom: number, anchor: ZoomAnchor | null, settle: boolean): void {
    const target = clampZoom(targetZoom);
    if (target === reader.zoom) return;
    if (zoomSettleTimer !== undefined) {
      window.clearTimeout(zoomSettleTimer);
      zoomSettleTimer = undefined;
    }
    const token = ++zoomActionSeq;
    zoomSyncDeferred = true;
    startLayer(target);
    reader.zoom = target;
    if (anchor) {
      applyAnchor(anchor, () => {
        if (token !== zoomActionSeq) return;
        if (!settle) finishZoomSync();
      });
    } else if (!settle) {
      finishZoomSync();
    }
    if (settle) {
      zoomSettleTimer = window.setTimeout(() => {
        zoomSettleTimer = undefined;
        if (token !== zoomActionSeq) return;
        finishZoomSync();
      }, ZOOM_SETTLE_MS);
    }
  }

  /** Change zoom while keeping the page point under the viewport centre in place. */
  function zoomTo(nextZoom: number): void {
    startZoom(nextZoom, captureAnchor(viewport.w / 2, viewport.h / 2), false);
  }

  function zoomBy(factor: number): void {
    reader.fit = 'custom';
    startZoom(reader.zoom * factor, captureAnchor(viewport.w / 2, viewport.h / 2), true);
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
    if (presenting) return;
    if (event.pointerType === 'mouse') {
      // Pointer tool selects text; the hand tool pans a zoomed page.
      if (event.button !== 0) return;
      if (!handTool && port.hitTest) {
        clearSelection();
        void beginSelection(event);
        return;
      }
      if (!canPan) return;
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
    // Touch gestures are shared by the mobile shell and by touchscreen PCs in the desktop shell.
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
    if (presenting) return;
    if (selecting) {
      updateSelection(event.clientX, event.clientY);
      return;
    }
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
    if (presenting) return;
    if (selecting) {
      void finalizeSelection();
      return;
    }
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
        reader.fit = 'custom';
        // The tiles on screen are full resolution, so keeping them is what avoids a blur when
        // the gesture ends; the new zoom renders into a fresh layer behind them.
        startZoom(pinchStartZoom * ratio, pinchAnchor, false);
      }
      pinchAnchor = null;
      return;
    }
  }

  /** Desktop shortcuts: page navigation and zoom without touching the toolbar. */  $effect(() => {
    if (shell !== 'desktop') return;
    const onKey = (event: KeyboardEvent) => {
      if (presenting) return;
      if (
        event.key === 'F5' &&
        isTauri() &&
        !event.ctrlKey &&
        !event.metaKey &&
        !event.altKey
      ) {
        event.preventDefault();
        startPresentation(event.shiftKey);
        return;
      }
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

  /** Presentation keys are deliberately limited to navigation and exit. */
  $effect(() => {
    if (!presenting) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.ctrlKey || event.metaKey || event.altKey) return;
      switch (event.key) {
        case 'ArrowLeft':
        case 'ArrowUp':
        case 'PageUp':
        case 'Backspace':
          event.preventDefault();
          presentationMove(-1);
          break;
        case 'ArrowRight':
        case 'ArrowDown':
        case 'PageDown':
        case ' ':
        case 'Spacebar':
          event.preventDefault();
          presentationMove(1);
          break;
        case 'Home':
          event.preventDefault();
          presentationJump(0);
          break;
        case 'End':
          event.preventDefault();
          presentationJump(count - 1);
          break;
        case 'Escape':
          event.preventDefault();
          void exitPresentation();
          break;
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  /** Wake lock, Android immersive mode and browser fullscreen/history stay in sync while presenting. */
  $effect(() => {
    if (!presenting) return;
    const onVisibility = () => {
      if (document.visibilityState === 'visible') {
        nativePresentationBridge()?.setPresentationActive?.(true);
        void acquirePresentationWakeLock();
      } else {
        releasePresentationWakeLock();
      }
    };
    document.addEventListener('visibilitychange', onVisibility);
    return () => document.removeEventListener('visibilitychange', onVisibility);
  });

  $effect(() => {
    if (!presenting || isTauri()) return;
    const onFullscreen = () => {
      if (presenting && !document.fullscreenElement) void exitPresentation();
    };
    const onPopState = () => {
      if (!presenting) return;
      // The entry pushed on enter has already been popped; do not call history.back() again.
      presentationHistoryPushed = false;
      void exitPresentation();
    };
    document.addEventListener('fullscreenchange', onFullscreen);
    window.addEventListener('popstate', onPopState);
    return () => {
      document.removeEventListener('fullscreenchange', onFullscreen);
      window.removeEventListener('popstate', onPopState);
    };
  });

  $effect(() => {
    if (!presentMenu) return;
    const onPointerDown = (event: PointerEvent) => {
      if ((event.target as HTMLElement | null)?.closest('.present-wrap')) return;
      presentMenu = false;
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') presentMenu = false;
    };
    window.addEventListener('pointerdown', onPointerDown);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('pointerdown', onPointerDown);
      window.removeEventListener('keydown', onKey);
    };
  });

  function handleMore(action: MoreAction): void {
    switch (action) {
      case 'present':
        app.sheet = null;
        startPresentation(true);
        break;
      case 'attachments':
        app.sheet = 'attachments';
        break;
      case 'bookmark':
        toggleBookmark(pageIndex);
        showToast(
          isBookmarked(pageIndex)
            ? strings.bookmarkAdded(pageIndex + 1)
            : strings.bookmarkRemoved
        );
        break;
      case 'theme':
        toggleTheme();
        break;
      case 'share':
      case 'export':
        showToast(strings.unavailableOnWeb);
        break;
      case 'info':
        app.sheet = 'info';
        break;
      case 'settings':
        app.sheet = 'settings';
        break;
    }
  }

  /** Open the left navigation drawer from the bottom pill. */
  function openDrawer(): void {
    if (
      app.browseTab !== 'thumbs' &&
      app.browseTab !== 'outline' &&
      app.browseTab !== 'bookmarks'
    ) {
      app.browseTab = 'thumbs';
    }
    app.sheet = 'drawer';
  }

  /** Picking a page in the mobile drawer jumps there and closes the drawer. */
  function pickFromDrawer(page: number): void {
    goTo(page);
    app.sheet = null;
  }

  function closeReader(): void {
    app.screen = 'home';
    app.sheet = null;
    clearPageToast();
    void port.close();
    clearSelection();
  }

  // ------------------------------------------------------------------ selection

  interface PageHit {
    slot: PageLayout;
    xMm: number;
    yMm: number;
  }

  /** Page under a client point, with the position converted to page millimetres. */
  function pagePointAt(clientX: number, clientY: number): PageHit | null {
    const el = stage;
    if (!el || !doc) return null;
    const rect = el.getBoundingClientRect();
    const x = clientX - rect.left + el.scrollLeft;
    const y = clientY - rect.top + el.scrollTop;
    for (const slot of layout.pages) {
      if (x < slot.x || x > slot.x + slot.w || y < slot.y || y > slot.y + slot.h) continue;
      const mm = doc.pageSizesMm[slot.page];
      if (!mm) return null;
      return {
        slot,
        xMm: ((x - slot.x) / slot.w) * mm[0],
        yMm: ((y - slot.y) / slot.h) * mm[1]
      };
    }
    return null;
  }

  /** Screen position where the selection toolbar should appear. */
  function placeSelectionToolbar(clientX: number, clientY: number): void {
    const el = stage;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    selectionToolbar = {
      x: Math.min(Math.max(12, clientX - rect.left), rect.width - 200),
      y: Math.max(12, clientY - rect.top - 56)
    };
  }

  function clearSelection(): void {
    selection = null;
    selectionAnchor = null;
    selectionToolbar = null;
    selecting = false;
  }

  async function copySelection(): Promise<void> {
    if (!selection?.text) return;
    try {
      if (!(await copyText(selection.text))) throw new Error('clipboard refused');
      showToast(strings.copiedChars(selection.text.length));
    } catch {
      showToast(strings.copyFailed);
    }
  }

  let selectionFrame = 0;
  /** Last drag point, so release can finish the selection that the rAF throttle skipped. */
  let lastPointer: { x: number; y: number } | null = null;

  function updateSelection(clientX: number, clientY: number): void {
    lastPointer = { x: clientX, y: clientY };
    if (!selectionAnchor || !port.selection) return;
    if (selectionFrame) return;
    selectionFrame = requestAnimationFrame(() => {
      selectionFrame = 0;
      const hit = pagePointAt(clientX, clientY);
      if (!hit || !selectionAnchor || !port.selection) return;
      void port
        .hitTest?.(hit.slot.page, hit.xMm, hit.yMm)
        .then((focus) => {
          if (!focus || !selectionAnchor || !port.selection) return;
          return port.selection(selectionAnchor, focus);
        })
        .then((result) => {
          if (!result) return;
          selection = result;
          placeSelectionToolbar(clientX, clientY);
        })
        .catch(() => {
          /* empty area: keep the previous selection */
        });
    });
  }

  /**
   * Finish the selection at the release point.
   *
   * Move events are throttled to one per frame, so a quick drag can end before the last point
   * was processed and the highlight stopped one character short; releasing re-evaluates the
   * final pointer position without the throttle.
   */
  async function finalizeSelection(): Promise<void> {
    const point = lastPointer;
    const anchor = selectionAnchor;
    selecting = false;
    selectionAnchor = null;
    lastPointer = null;
    if (!point || !anchor || !port.hitTest || !port.selection) {
      if (!selection?.text) clearSelection();
      return;
    }
    const hit = pagePointAt(point.x, point.y);
    if (!hit) {
      if (!selection?.text) clearSelection();
      return;
    }
    try {
      const focus = await port.hitTest(hit.slot.page, hit.xMm, hit.yMm);
      if (!focus) {
        if (!selection?.text) clearSelection();
        return;
      }
      selection = await port.selection(anchor, focus);
      placeSelectionToolbar(point.x, point.y);
    } catch {
      /* keep whatever was selected */
    }
  }

  async function beginSelection(event: PointerEvent): Promise<void> {
    if (!port.hitTest) return;
    const hit = pagePointAt(event.clientX, event.clientY);
    if (!hit) return;
    const position = await port.hitTest(hit.slot.page, hit.xMm, hit.yMm);
    if (!position) return;
    selectionAnchor = position;
    selecting = true;
    selection = { text: '', rects: [] };
  }

  /** Highlight rectangles of a page, in CSS pixels inside the page box. */
  function pageHighlights(page: number): { kind: 'search' | 'selection'; rects: [number, number, number, number][] }[] {
    if (presenting) return [];
    const slot = layout.pages.find((entry) => entry.page === page);
    const mm = doc?.pageSizesMm[page];
    if (!slot || !mm) return [];
    const groups: { kind: 'search' | 'selection'; rects: [number, number, number, number][] }[] = [];
    const searchRects = reader.hits
      .filter((hit) => hit.page === page)
      .flatMap((hit) => hit.rectsMm ?? []);
    if (searchRects.length > 0) groups.push({ kind: 'search', rects: searchRects });
    const selected = selection?.rects.find((entry) => entry.page === page);
    if (selected && selected.rects.length > 0) {
      groups.push({ kind: 'selection', rects: selected.rects });
    }
    return groups;
  }

  function toCss(rect: [number, number, number, number], slot: { page: number; w: number; h: number }): string {
    const mm = doc?.pageSizesMm[slot.page];
    const sx = mm ? slot.w / mm[0] : 1;
    const sy = mm ? slot.h / mm[1] : 1;
    return `left:${rect[0] * sx}px;top:${rect[1] * sy}px;width:${rect[2] * sx}px;height:${rect[3] * sy}px`;
  }

  async function toggleFullscreen(): Promise<void> {
    if (!isTauri()) {
      if (document.fullscreenElement) await document.exitFullscreen();
      else await document.documentElement.requestFullscreen();
      return;
    }
    const { getCurrentWindow } = await import('@tauri-apps/api/window');
    const current = getCurrentWindow();
    await current.setFullscreen(!(await current.isFullscreen()));
  }

  /** Zoom label shown in the toolbar's preset button. */
  const zoomLabel = $derived(
    reader.fit === 'page' ? strings.fitPage : reader.fit === 'width' ? strings.fitShort : strings.fitCustom
  );

  function openFromMenu(): void {
    app.screen = 'home';
    // The home screen mounts on the next tick and then listens for this.
    setTimeout(() => window.dispatchEvent(new CustomEvent('ofdbox:open')), 80);
  }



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
  <div class="stage-wrap">
  <!-- svelte-ignore a11y_click_events_have_key_events -->
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <main
    class="stage"
    class:pannable={canPan}
    class:hand={handTool}
    class:dragging
    bind:this={stage}
    use:blockNativePinch
    onscroll={handleScroll}
    onpointerdown={onStagePointerDown}
    onpointermove={onStagePointerMove}
    onpointerup={endPointer}
    onpointercancel={endPointer}
    onclick={onStageClick}
  >
    <div
      class="content"
      style="width:{layout.totalWidth}px;height:{layout.totalHeight}px;transform:{pinching
        ? `scale(${previewScale})`
        : 'none'};transform-origin:{pinching
        ? `${pinchFocus.x * pinchStartZoom}px ${pinchFocus.y * pinchStartZoom}px`
        : '0 0'}"
    >
      {#each [...layersSnapshot()].reverse() as layer (layer.id)}
        <!-- Older layers paint above the one being rendered: the reader keeps seeing the tiles
             of the previous zoom until the new layer is complete, then it is dropped. -->
        <div class="tile-layer">
          {#each layerPages[layer.id] ?? [] as page (page.page)}
            {@const target =
              layer.id === activeLayer
                ? null
                : layout.pages.find((entry) => entry.page === page.page)}
            <div
              class="page"
              style="left:{page.x}px;top:{page.y}px;width:{page.w}px;height:{page.h}px;transform:{target
                ? `translate(${target.x - page.x}px, ${target.y - page.y}px) scale(${target.w / page.w})`
                : 'none'};transform-origin:0 0"
            >
              {#each page.slots as slot (keyId(slot.key))}
                {#if imgTiles}
                  <img
                    class="tile"
                    src={imgTileUrl(slot.key)}
                    alt=""
                    decoding="async"
                    loading={slot.priority === 0 ? 'eager' : 'lazy'}
                    fetchpriority={slot.priority === 0 ? 'high' : 'low'}
                    draggable="false"
                    style="left:{slot.x}px;top:{slot.y}px;width:{slot.w}px;height:{slot.h}px"
                    onload={() => {
                      if (layer.id !== activeLayer) return;
                      imgLoaded.add(keyId(slot.key));
                      releaseLayers();
                    }}
                    onerror={() => void retryImgTile(slot.key)}
                  />
                {:else}
                  <canvas
                    use:tileCanvas={{ slot, layer: layer.id }}
                    class="tile"
                    style="left:{slot.x}px;top:{slot.y}px;width:{slot.w}px;height:{slot.h}px"
                  ></canvas>
                {/if}
              {/each}
              {#each pageHighlights(page.page) as group (group.kind)}
                {#each group.rects as rect, index (`${group.kind}-${index}`)}
                  <span
                    class="highlight"
                    class:search={group.kind === 'search'}
                    class:selected={group.kind === 'selection'}
                    style={toCss(rect, page)}
                  ></span>
                {/each}
              {/each}
            </div>
          {/each}
        </div>
      {/each}
    </div>
  </main>
    <div class="paint-cover" class:gone={firstPaint}></div>
    {#if !presenting && missingFonts.length > 0}
      <div class="font-missing" role="status">
        <span class="font-missing-text">{strings.missingFonts(missingFonts)}</span>
        <button class="font-missing-action" disabled={fontBusy} onclick={() => void loadMissingFonts()}>
          {fontBusy ? strings.loading : strings.loadFallbackFonts}
        </button>
        <button class="font-missing-close" aria-label={strings.ignore} onclick={() => (missingFonts = [])}>
          <Icon name="x" size={12} />
        </button>
      </div>
    {/if}
  </div>
  {#if !presenting && selectionToolbar && selection?.text}
    <div
      class="selection-bar"
      style="left:{selectionToolbar.x}px;top:{selectionToolbar.y}px"
    >
      <span class="selection-count">{strings.selectedChars(selection.text.length)}</span>
      <button class="selection-action" onclick={() => void copySelection()}>
        <Icon name="download" size={13} />{strings.copy}
      </button>
      <button class="selection-close" onclick={clearSelection} aria-label={strings.cancelSelection}>
        <Icon name="x" size={13} />
      </button>
    </div>
  {/if}
{/snippet}

{#if presenting}
  <!-- svelte-ignore a11y_click_events_have_key_events a11y_no_noninteractive_element_interactions -->
  <div
    class="presentation"
    tabindex="-1"
    class:desktop={shell === 'desktop'}
    class:mobile={shell === 'mobile'}
    class:hud-hidden={!presentationHud}
    role="dialog"
    aria-modal="true"
    aria-label={strings.present}
    onclick={onPresentationClick}
    oncontextmenu={onPresentationContextMenu}
    onpointerdown={onPresentationPointerDown}
    onpointermove={onPresentationPointerMove}
    onpointerup={onPresentationPointerUp}
    onpointercancel={onPresentationPointerCancel}
    onwheel={onPresentationWheel}
  >
    {@render stageView()}
    <div class="presentation-hud" class:visible={presentationHud} data-presentation-controls>
      <button
        class="presentation-btn"
        aria-label={strings.previousPage}
        onclick={() => presentationMove(-1)}><Icon name="chevron-left" size={20} /></button
      >
      <span class="presentation-page">{pageIndex + 1} / {count}</span>
      <button
        class="presentation-btn"
        aria-label={strings.nextPage}
        onclick={() => presentationMove(1)}><Icon name="chevron-right" size={20} /></button
      >
      <span class="presentation-divider"></span>
      <button
        class="presentation-btn"
        aria-label={strings.presentExit}
        title={strings.presentExit}
        onclick={() => void exitPresentation()}><Icon name="x" size={17} /></button
      >
    </div>
    {#if presentationHint && presentationHud}
      <div class="presentation-hint">
        {shell === 'mobile' ? strings.presentHintMobile : strings.presentHintDesktop}
      </div>
    {/if}
    {#if presentationToast}
      <div class="presentation-toast" role="status" aria-live="polite">{presentationToast}</div>
    {/if}
  </div>
{:else if shell === 'desktop'}
  <TitleBar docName={doc?.name ?? ''} />

  <div class="toolbar">
    <div class="tb-side">
      <button class="primary" onclick={openFromMenu}>
        <Icon name="folder" size={15} />{strings.open}
      </button>
      <button class="round" onclick={closeReader} title={strings.recentDocuments}>
        <Icon name="clock" size={16} />
      </button>
      <span class="vdiv"></span>
      <div class="tools">
        <button class="tool" class:on={!handTool} onclick={() => (handTool = false)} title={strings.pointerTool}>
          <Icon name="cursor" size={16} />
        </button>
        <button
          class="tool"
          class:on={handTool}
          onclick={() => (handTool = true)}
          title={strings.handTool}><Icon name="hand" size={16} /></button
        >
      </div>
    </div>

    <div class="tb-center">
      <div class="group">
        <button
          class="g"
          onclick={() => goTo(pageIndex - 1)}
          disabled={pageIndex <= 0}
          aria-label={strings.previousPage}><Icon name="chevron-left" size={16} /></button
        >
        <span class="g-value pg mono">{pageIndex + 1}<em>/ {count}</em></span>
        <button
          class="g"
          onclick={() => goTo(pageIndex + 1)}
          disabled={pageIndex >= count - 1}
          aria-label={strings.nextPage}><Icon name="chevron-right" size={16} /></button
        >
      </div>

      <div class="group">
        <button class="g preset" onclick={() => (zoomMenu = !zoomMenu)} aria-expanded={zoomMenu}>
          {zoomLabel}
          <Icon name="chevron-down" size={13} />
        </button>
        <button class="g" onclick={() => zoomBy(1 / 1.25)} aria-label={strings.zoomOut}>
          <Icon name="minus" size={15} />
        </button>
        <span class="g-value zm mono">{Math.round(zoom * 100)}%</span>
        <button class="g" onclick={() => zoomBy(1.25)} aria-label={strings.zoomIn}>
          <Icon name="plus" size={15} />
        </button>
        <button class="g" onclick={() => void toggleFullscreen()} aria-label={strings.fullscreen}>
          <Icon name="expand" size={14} />
        </button>
        <div class="present-wrap">
          <button
            class="g"
            onclick={() => startPresentation(false)}
            aria-label={strings.present}
            title={isTauri() ? `${strings.present} (F5)` : strings.present}
          >
            <Icon name="play" size={14} />
          </button>
          <button
            class="g caret"
            onclick={() => (presentMenu = !presentMenu)}
            aria-label={strings.presentFromStart}
            title={isTauri() ? `${strings.presentFromStart} (Shift+F5)` : strings.presentFromStart}
            aria-expanded={presentMenu}
          >
            <Icon name="chevron-down" size={12} />
          </button>
          {#if presentMenu}
            <div class="present-menu">
              <button
                onclick={() => {
                  presentMenu = false;
                  startPresentation(false);
                }}>{strings.present}</button
              >
              <button
                onclick={() => {
                  presentMenu = false;
                  startPresentation(true);
                }}>{strings.presentFromStart}</button
              >
            </div>
          {/if}
        </div>
      </div>

      {#if zoomMenu}
        <div class="zoom-menu">
          <button
            onclick={() => {
              reader.fit = 'width';
              zoomMenu = false;
            }}>{strings.fitWidth}</button
          >
          <button
            onclick={() => {
              reader.fit = 'page';
              zoomMenu = false;
            }}>{strings.fitPage}</button
          >
          <button
            onclick={() => {
              reader.fit = 'custom';
              zoomMenu = false;
              zoomTo(1);
            }}>{strings.fitActual}</button
          >
        </div>
      {/if}
    </div>

    <div class="tb-side right">
      <span class="cont-label">{strings.continuous}</span>
      <button
        class="switch"
        class:on={reader.continuous}
        onclick={() => (reader.continuous = !reader.continuous)}
        aria-label={strings.continuousScroll}><span></span></button
      >
      <button
        class="round"
        onclick={() => {
          app.railHidden = false;
          railSearch = true;
        }}
        aria-label={strings.search}><Icon name="search" size={16} /></button
      >
      <span class="engine" title={engineKind === 'gpu' ? strings.engineGpu : strings.engineCpu}
        ><i></i>{engineBadge}</span
      >
      <button class="round" onclick={() => (app.sheet = 'settings')} aria-label={strings.settings}>
        <Icon name="settings" size={16} />
      </button>
      <button class="round" onclick={() => toggleTheme()} aria-label={strings.theme}>
        <Icon name={app.theme === 'dark' ? 'sun' : 'moon'} size={16} />
      </button>
    </div>
  </div>

  <div class="work">
    <nav class="icon-rail">
      <button
        class="rail-btn"
        class:on={!app.railHidden && !railSearch && app.browseTab === 'thumbs'}
        onclick={() => selectPanel('thumbs')}
        title={strings.pagesTitle}><Icon name="grid" size={17} /></button
      >
      <button
        class="rail-btn"
        class:on={!app.railHidden && !railSearch && app.browseTab === 'outline'}
        onclick={() => selectPanel('outline')}
        title={strings.outline}><Icon name="list" size={17} /></button
      >
      <button
        class="rail-btn"
        class:on={!app.railHidden && !railSearch && app.browseTab === 'attachments'}
        onclick={() => selectPanel('attachments')}
        title={strings.attachments}><Icon name="file" size={17} /></button
      >
      <button
        class="rail-btn"
        class:on={!app.railHidden && !railSearch && app.browseTab === 'bookmarks'}
        onclick={() => selectPanel('bookmarks')}
        title={strings.bookmarks}><Icon name="bookmark" size={17} /></button
      >
      <button
        class="rail-btn"
        class:on={!app.railHidden && railSearch}
        onclick={() => {
          app.railHidden = false;
          railSearch = true;
        }}
        title={strings.search}><Icon name="search" size={17} /></button
      >
      <button class="rail-btn" onclick={closeReader} title={strings.recentDocuments}>
        <Icon name="clock" size={17} />
      </button>
      <span class="rail-grow"></span>
      <button
        class="rail-btn"
        onclick={() => showToast(strings.keyboardHelp)}
        title={strings.help}><Icon name="help" size={17} /></button
      >
    </nav>

    {#if !app.railHidden}
      <section class="panel">
        <header class="panel-head">
          <span class="panel-title"
            >{panelTitle}{#if !railSearch && app.browseTab === 'thumbs'}<em>{count}</em>{/if}</span
          >
          <button
            class="round small"
            onclick={() => (app.railHidden = true)}
            aria-label={strings.collapsePanel}>
            <Icon name={railSearch ? 'x' : 'chevron-left'} size={14} />
          </button>
        </header>
        <div class="panel-body">
          {#if railSearch}
            <SearchPanel {port} onBack={() => (railSearch = false)} onPick={goTo} />
          {:else}
            <BrowsePanel
              {port}
              current={pageIndex}
              onPick={goTo}
              bare
              thumbWidth={120}
              thumbHeight={170}
            />
          {/if}
        </div>
      </section>
    {/if}

    <section class="stage-wrap">
      {@render stageView()}
      <div class="float-pill">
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
    </section>
  </div>

  <footer class="statusbar">
    <span class="sb-left"
      >{doc?.name ?? strings.documentNotOpen}{#if count > 0} · {strings.pages(count)}{/if} ·
      {handTool ? strings.panTool : strings.selectTool}</span
    >
    <span class="sb-center">
      {#if doc}
        {formatPageSize(doc.pageSizesMm[0])} · {layout.pages[0]?.dpi ?? 0} DPI
      {:else}
        OFD · PDF · DOCX · PPTX · MD
      {/if}
    </span>
    <span class="sb-right">{strings.pageIndicator(count > 0 ? pageIndex + 1 : 0, count)}</span>
  </footer>
{:else}
  <div class="mobile-reader" class:immersive={!chromeVisible}>
    {#if chromeVisible}
      <TopBar
        title={doc?.name ?? strings.appName}
        onBack={closeReader}
        onSearch={() => (app.sheet = 'search')}
        onPresent={() => startPresentation(false)}
        onMore={() => (app.sheet = 'more')}
      />
      <div class="hairline"></div>
    {/if}

    {@render stageView()}

    {#if chromeVisible}
      <div class="pill-row">
        <PagePill
          page={pageIndex + 1}
          {count}
          {zoom}
          onPrev={() => goTo(pageIndex - 1)}
          onNext={() => goTo(pageIndex + 1)}
          onZoomOut={() => zoomBy(1 / 1.25)}
          onZoomIn={() => zoomBy(1.25)}
          onOpenDrawer={openDrawer}
        />
      </div>
    {/if}

    {#if pageToast && !chromeVisible}
      <div class="page-toast" role="status" aria-live="polite">
        {pageToast.page} / {pageToast.count}
      </div>
    {/if}

    {#if app.sheet === 'drawer'}
      <Drawer
        {port}
        title={doc?.name ?? strings.appName}
        current={pageIndex}
        onClose={() => (app.sheet = null)}
        onPick={pickFromDrawer}
      />
    {/if}

    <Sheet open={app.sheet === 'attachments'} onClose={() => (app.sheet = null)}>
      <BrowsePanel
        {port}
        current={pageIndex}
        onPick={(page) => {
          goTo(page);
          app.sheet = null;
        }}
        allowedTabs={['attachments']}
        tab="attachments"
      />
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
        docName={doc?.name ?? strings.appName}
        page={pageIndex + 1}
        {count}
        night={app.theme === 'dark'}
        bookmarked={isBookmarked(pageIndex)}
        {attachmentCount}
        onAction={handleMore}
      />
    </Sheet>

    <Sheet open={app.sheet === 'info'} onClose={() => (app.sheet = null)}>
      {#if doc}
        <DocInfoPanel {doc} />
      {/if}
    </Sheet>

    <Sheet open={app.sheet === 'settings'} onClose={() => (app.sheet = null)}>
      <SettingsPanel {port} />
    </Sheet>
  </div>
{/if}

{#if !presenting && shell === 'desktop'}
  <Dialog
    open={app.sheet === 'settings'}
    title={strings.renderSettings}
    hint={strings.renderSettingsHint}
    onClose={() => (app.sheet = null)}
  >
    <RenderSettingsDialog {port} onClose={() => (app.sheet = null)} />
  </Dialog>
{/if}

<style>
  /* ---------------------------------------------------------------- presentation */
  .presentation {
    position: absolute;
    inset: 0;
    z-index: 45;
    display: flex;
    overflow: hidden;
    background: #000;
    color: #fff;
    user-select: none;
    -webkit-user-select: none;
  }

  .presentation .stage-wrap {
    position: relative;
    display: flex;
    flex: 1 1 auto;
    min-width: 0;
    min-height: 0;
  }

  .presentation .stage {
    flex: 1 1 auto;
    overflow: hidden;
    background: #000;
    touch-action: none;
    cursor: inherit;
    scrollbar-width: none;
  }

  .presentation .stage::-webkit-scrollbar {
    display: none;
  }

  .presentation .paint-cover {
    background: #000;
  }

  .presentation .page {
    border-radius: 0;
    box-shadow: none;
  }

  .presentation.desktop.hud-hidden {
    cursor: none;
  }

  .presentation-hud {
    position: absolute;
    left: 50%;
    bottom: calc(22px + env(safe-area-inset-bottom, 0px));
    z-index: 10;
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 5px 8px;
    border: 1px solid rgba(255, 255, 255, 0.14);
    border-radius: 999px;
    background: rgba(18, 20, 25, 0.82);
    box-shadow: 0 8px 26px rgba(0, 0, 0, 0.28);
    color: #fff;
    opacity: 0;
    visibility: hidden;
    pointer-events: none;
    transform: translateX(-50%);
    transition: opacity 140ms ease, visibility 140ms ease;
  }

  .presentation-hud.visible {
    opacity: 1;
    visibility: visible;
    pointer-events: auto;
  }

  .presentation-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 38px;
    height: 38px;
    border-radius: 50%;
    color: #fff;
  }

  .presentation-btn:hover {
    background: rgba(255, 255, 255, 0.14);
  }

  .presentation-page {
    min-width: 64px;
    padding: 0 4px;
    font-size: 13px;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    text-align: center;
    white-space: nowrap;
  }

  .presentation-divider {
    width: 1px;
    height: 22px;
    margin: 0 3px;
    background: rgba(255, 255, 255, 0.18);
  }

  .presentation-hint {
    position: absolute;
    left: 50%;
    bottom: calc(78px + env(safe-area-inset-bottom, 0px));
    z-index: 10;
    padding: 6px 12px;
    border-radius: 999px;
    background: rgba(18, 20, 25, 0.64);
    color: rgba(255, 255, 255, 0.82);
    font-size: 12px;
    width: max-content;
    max-width: calc(100vw - 32px);
    white-space: normal;
    text-align: center;
    pointer-events: none;
    transform: translateX(-50%);
  }

  .presentation-toast {
    position: absolute;
    left: 50%;
    bottom: calc(28px + env(safe-area-inset-bottom, 0px));
    z-index: 11;
    padding: 8px 16px;
    border-radius: 999px;
    background: rgba(18, 20, 25, 0.84);
    color: #fff;
    font-size: 13px;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    pointer-events: none;
    transform: translateX(-50%);
  }

  .presentation.mobile .presentation-hud {
    bottom: calc(18px + env(safe-area-inset-bottom, 0px));
  }

  .presentation.mobile .presentation-btn {
    width: 44px;
    height: 44px;
  }

  @media (max-width: 480px) {
    .presentation-hint {
      max-width: calc(100vw - 32px);
      white-space: normal;
      text-align: center;
    }
  }

  /* ---------------------------------------------------------------- desktop shell */
  /* Sizes come from design/ofdbox-reader-desktop (node n12): title 40, command 56,
     status 28, buttons 34/28, rail 56, panel 288. */

  .toolbar {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    height: 56px;
    padding: 0 16px;
    background: var(--bg);
    border-bottom: 1px solid var(--border);
  }

  .tb-side {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .tb-side.right {
    gap: 4px;
  }

  .primary {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    height: 34px;
    padding: 0 14px;
    border-radius: 8px;
    background: var(--brand);
    color: #fff;
    font-size: 12px;
    font-weight: 600;
  }

  .primary:hover {
    filter: brightness(1.06);
  }

  .round {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 34px;
    height: 34px;
    border-radius: 8px;
    color: var(--muted);
  }

  .round:hover {
    background: var(--surface-2);
    color: var(--ink);
  }

  .round.small {
    width: 28px;
    height: 28px;
    border-radius: 6px;
  }

  .vdiv {
    width: 1px;
    height: 22px;
    background: var(--border);
  }

  .tools {
    display: flex;
    align-items: center;
    gap: 2px;
    height: 32px;
    padding: 0 3px;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--bg);
  }

  .tool {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 28px;
    border-radius: 6px;
    color: var(--muted);
  }

  .tool.on {
    background: var(--brand-soft);
    color: var(--brand);
  }

  .tb-center {
    position: relative;
    display: flex;
    align-items: center;
    gap: 12px;
  }

  .group {
    display: flex;
    align-items: center;
    gap: 2px;
    height: 34px;
    padding: 0 2px;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--bg);
  }

  .g {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 30px;
    height: 30px;
    border-radius: 6px;
    color: var(--muted);
  }

  .g:hover:not(:disabled) {
    background: var(--surface-2);
  }

  .g:disabled {
    opacity: 0.35;
    cursor: default;
  }

  .g-value {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    height: 30px;
    font-size: 12px;
    color: var(--ink);
  }

  .g-value.pg {
    width: 80px;
    gap: 4px;
    font-size: 13px;
    font-weight: 600;
  }

  .g-value.pg em {
    font-style: normal;
    font-size: 12px;
    font-weight: 400;
    color: var(--muted-2);
  }

  .g-value.zm {
    width: 54px;
    font-weight: 500;
  }

  .preset {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    width: auto;
    height: 30px;
    padding: 0 8px;
    border-radius: 6px;
    background: var(--surface-2);
    color: var(--muted);
    font-size: 12px;
    font-weight: 500;
  }

  .zoom-menu {
    position: absolute;
    top: 48px;
    left: 50%;
    z-index: 40;
    min-width: 180px;
    padding: 6px;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--bg);
    box-shadow: var(--shadow-page);
    transform: translateX(-50%);
  }

  .zoom-menu button {
    display: block;
    width: 100%;
    height: 30px;
    padding: 0 10px;
    border-radius: 6px;
    font-size: 12px;
    text-align: left;
  }

  .zoom-menu button:hover {
    background: var(--surface-2);
  }

  .present-wrap {
    position: relative;
    display: flex;
    align-items: center;
  }

  .present-wrap .g.caret {
    width: 20px;
  }

  .present-menu {
    position: absolute;
    top: 38px;
    right: 0;
    z-index: 50;
    min-width: 170px;
    padding: 6px;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--bg);
    box-shadow: var(--shadow-page);
  }

  .present-menu button {
    display: block;
    width: 100%;
    height: 30px;
    padding: 0 10px;
    border-radius: 6px;
    font-size: 12px;
    text-align: left;
    white-space: nowrap;
  }

  .present-menu button:hover {
    background: var(--surface-2);
  }

  .cont-label {
    font-size: 11px;
    color: var(--muted);
  }

  .switch {
    position: relative;
    width: 32px;
    height: 18px;
    padding: 2px;
    border-radius: 9px;
    background: var(--track);
    transition: background 140ms ease;
  }

  .switch span {
    display: block;
    width: 14px;
    height: 14px;
    border-radius: 50%;
    background: #fff;
    box-shadow: 0 1px 2px rgba(0, 0, 0, 0.25);
    transition: transform 140ms ease;
  }

  .switch.on {
    background: var(--brand);
  }

  .switch.on span {
    transform: translateX(14px);
  }

  .engine {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 26px;
    padding: 0 10px;
    border-radius: 999px;
    background: var(--surface-2);
    font-size: 10px;
    font-weight: 600;
    color: var(--muted);
  }

  .engine i {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: #12a150;
  }

  .work {
    display: flex;
    flex: 1 1 auto;
    min-height: 0;
    overflow: hidden;
  }

  .icon-rail {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    width: 56px;
    padding: 12px 0;
    background: var(--surface-2);
    border-right: 1px solid var(--border);
  }

  .rail-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 36px;
    height: 36px;
    border-radius: 9px;
    color: var(--muted-2);
  }

  .rail-btn:hover {
    background: var(--hover);
    color: var(--ink);
  }

  .rail-btn.on {
    background: var(--brand-soft);
    color: var(--brand);
  }

  .rail-grow {
    flex: 1 1 auto;
  }

  .panel {
    display: flex;
    flex-direction: column;
    width: 288px;
    min-width: 240px;
    background: var(--bg);
    border-right: 1px solid var(--border);
  }

  .panel-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    height: 56px;
    padding: 0 16px;
  }

  .panel-title {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: 14px;
    font-weight: 600;
    color: var(--ink);
  }

  .panel-title em {
    font-style: normal;
    font-size: 11px;
    font-weight: 400;
    color: var(--muted-2);
  }

  .panel-body {
    flex: 1 1 auto;
    min-height: 0;
    overflow: hidden;
    /* Two columns of 120x170 inside a 288px panel, as in the design. */
    --thumb-cols: 2;
    --thumb-frame-h: 170px;
  }

  .stage-wrap {
    position: relative;
    display: flex;
    flex: 1 1 auto;
    min-width: 0;
  }

  .float-pill {
    position: absolute;
    left: 50%;
    bottom: 18px;
    z-index: 6;
    transform: translateX(-50%);
  }

  .statusbar {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    height: 28px;
    padding: 0 16px;
    background: var(--bar);
    border-top: 1px solid var(--hairline);
    font-size: 11px;
    color: var(--muted-2);
  }

  .sb-left,
  .sb-center,
  .sb-right {
    display: flex;
    align-items: center;
    gap: 8px;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .stage-wrap {
    position: relative;
    display: flex;
    flex: 1 1 auto;
    min-height: 0;
  }

  /* Covers the stage until the first page has painted, so opening never flashes blank. */
  .paint-cover {
    position: absolute;
    inset: 0;
    z-index: 5;
    background: var(--stage);
    pointer-events: none;
    transition: opacity 180ms ease;
  }

  .paint-cover.gone {
    opacity: 0;
  }

  .font-missing {
    position: absolute;
    left: 50%;
    bottom: 16px;
    z-index: 6;
    display: flex;
    align-items: center;
    gap: 10px;
    max-width: calc(100% - 32px);
    padding: 7px 8px 7px 12px;
    border: 1px solid var(--border-2);
    border-radius: 10px;
    background: var(--surface);
    box-shadow: 0 6px 20px rgba(0, 0, 0, 0.18);
    transform: translateX(-50%);
    font-size: 12px;
    color: var(--text-2);
  }

  .font-missing-text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .font-missing-action {
    flex: 0 0 auto;
    padding: 4px 9px;
    border: 1px solid var(--accent);
    border-radius: 7px;
    background: transparent;
    color: var(--accent);
    font-size: 12px;
    cursor: pointer;
  }

  .font-missing-action:disabled {
    opacity: 0.6;
    cursor: default;
  }

  .font-missing-close {
    flex: 0 0 auto;
    display: flex;
    padding: 3px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--text-3);
    cursor: pointer;
  }

  .stage {
    position: relative;
    flex: 1 1 auto;
    overflow: auto;
    background: var(--stage);
    /* The reader paints its own selection rectangles; native text selection would also grab the
       floating toolbar's label. */
    user-select: none;
    -webkit-user-select: none;
    /* Both axes: a zoomed-in page must pan horizontally as well as vertically. */
    touch-action: pan-x pan-y;
    -webkit-overflow-scrolling: touch;
    overscroll-behavior: contain;
    scrollbar-width: thin;
    scrollbar-color: var(--border-2) transparent;
  }

  /* The pointer tool selects text, so only the hand tool shows a grab cursor. */
  .stage.hand.pannable {
    cursor: grab;
  }

  .stage.hand.dragging {
    cursor: grabbing;
  }

  .stage.dragging {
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

  /* Pages of one zoom, mapped onto the current layout. */
  .tile-layer {
    position: absolute;
    inset: 0;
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

  /* Search hits and text selection are DOM overlays above the tile canvases. */
  .highlight {
    position: absolute;
    border-radius: 2px;
    pointer-events: none;
  }

  .highlight.search {
    background: rgba(250, 204, 21, 0.35);
    mix-blend-mode: multiply;
  }

  .highlight.selected {
    background: rgba(59, 91, 219, 0.28);
  }

  .selection-bar {
    position: absolute;
    z-index: 20;
    user-select: none;
    -webkit-user-select: none;
    display: flex;
    align-items: center;
    gap: 6px;
    height: 36px;
    padding: 0 6px 0 12px;
    border-radius: 10px;
    background: var(--bg);
    box-shadow: var(--shadow-pill);
  }

  .selection-count {
    font-size: 12px;
    color: var(--muted);
  }

  .selection-action {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 26px;
    padding: 0 10px;
    border-radius: 7px;
    background: var(--brand);
    color: #fff;
    font-size: 12px;
    font-weight: 600;
  }

  .selection-close {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 26px;
    height: 26px;
    border-radius: 7px;
    color: var(--muted);
  }

  .selection-close:hover {
    background: var(--surface-2);
  }

  /* ---------------------------------------------------------------- mobile shell */
  .mobile-reader {
    position: relative;
    display: flex;
    flex: 1 1 auto;
    flex-direction: column;
    min-height: 0;
    background: var(--bg);
  }

  /* Without the top bar, leave the OS status bar strip clear while reading. */
  .mobile-reader.immersive {
    padding-top: var(--inset-top);
  }

  .pill-row {
    position: absolute;
    left: 0;
    right: 0;
    bottom: calc(19px + var(--inset-bottom));
    z-index: 10;
    display: flex;
    justify-content: center;
    pointer-events: none;
  }

  .pill-row :global(.pill) {
    pointer-events: auto;
  }

  .page-toast {
    position: absolute;
    left: 50%;
    bottom: calc(19px + var(--inset-bottom));
    z-index: 30;
    display: flex;
    align-items: center;
    justify-content: center;
    min-width: 88px;
    height: 32px;
    padding: 0 16px;
    border-radius: var(--r-pill);
    background: rgba(20, 23, 28, 0.82);
    box-shadow: 0 4px 14px rgba(11, 18, 32, 0.2);
    color: #fff;
    font-family: 'Inter', var(--font-ui);
    font-size: 12px;
    font-weight: 600;
    line-height: 1.4;
    font-variant-numeric: tabular-nums;
    pointer-events: none;
    transform: translateX(-50%);
    animation: page-toast-in 140ms ease both;
  }

  @keyframes page-toast-in {
    from {
      opacity: 0;
      transform: translate(-50%, 4px);
    }
    to {
      opacity: 1;
      transform: translate(-50%, 0);
    }
  }
</style>
