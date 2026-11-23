<script lang="ts">
  import { untrack } from 'svelte';
  import {
    ThumbnailCancelled,
    cachedThumbnail,
    storeThumbnail,
    thumbnails
  } from '../lib/thumbnail-scheduler';
  import { uiLog } from '../lib/ui-log';
  import type { ReaderPort } from '../lib/port';

  interface Props {
    port: ReaderPort;
    page: number;
    width: number;
    height: number;
    /** Identifies the document (and reload) the page belongs to; part of the cache key. */
    version?: string;
    /** Higher renders first; the current page passes 1. Not reactive on purpose. */
    priority?: number;
  }

  const { port, page, width, height, version = '', priority = 0 }: Props = $props();

  let canvas = $state<HTMLCanvasElement | null>(null);

  function paint(el: HTMLCanvasElement, bitmap: ImageBitmap): void {
    const ctx = el.getContext('2d');
    if (!ctx) return;
    const scale = Math.min(el.width / bitmap.width, el.height / bitmap.height);
    const w = bitmap.width * scale;
    const h = bitmap.height * scale;
    ctx.clearRect(0, 0, el.width, el.height);
    ctx.drawImage(bitmap, (el.width - w) / 2, (el.height - h) / 2, w, h);
  }

  $effect(() => {
    const el = canvas;
    if (!el) return;
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const widthPx = Math.round(width * dpr);
    const heightPx = Math.round(height * dpr);
    // Assigning width/height clears the canvas, so only do it when the size really changes;
    // otherwise a priority change (the current page moved) would blank the thumbnail.
    if (el.width !== widthPx) el.width = widthPx;
    if (el.height !== heightPx) el.height = heightPx;

    const key = `${version}:${page}@${el.width}`;
    const order = untrack(() => priority);

    const cached = cachedThumbnail(key);
    if (cached) {
      paint(el, cached);
      return;
    }

    let cancelled = false;
    const load = (attempt: number) => {
      thumbnails
        .request(key, () => port.thumbnail({ page, widthPx: el.width }), order)
        .then((bitmap) => {
          // Keep the bitmap for the cache even if this cell is gone: it is small and a remount
          // would otherwise queue the same render again.
          storeThumbnail(key, bitmap);
          if (cancelled) return;
          paint(el, bitmap);
        })
        .catch((error: unknown) => {
          if (cancelled || error instanceof ThumbnailCancelled) return;
          uiLog("thumb " + page + " failed: " + String(error));
          // One retry: a thumbnail can fail while the engine is busy with a page render.
          if (attempt === 0) setTimeout(() => !cancelled && load(1), 250);
        });
    };
    load(0);

    return () => {
      // Do not cancel: completing the render fills the cache for the next mount.
      cancelled = true;
    };
  });
</script>

<canvas bind:this={canvas} style="width:{width}px;height:{height}px"></canvas>
