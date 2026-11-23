<script lang="ts">
  import { untrack } from 'svelte';
  import { ThumbnailCancelled, thumbnails } from '../lib/thumbnail-scheduler';
  import type { ReaderPort } from '../lib/port';

  interface Props {
    port: ReaderPort;
    page: number;
    width: number;
    height: number;
    /** Higher renders first; the current page passes 1. Not reactive on purpose. */
    priority?: number;
  }

  const { port, page, width, height, priority = 0 }: Props = $props();

  let canvas = $state<HTMLCanvasElement | null>(null);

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
    const key = `${page}@${el.width}`;
    const order = untrack(() => priority);
    let cancelled = false;

    thumbnails
      .request(key, () => port.thumbnail({ page, widthPx: el.width }), order)
      .then((bmp) => {
        if (cancelled) {
          bmp.close();
          return;
        }
        const ctx = el.getContext('2d');
        if (!ctx) return;
        ctx.clearRect(0, 0, el.width, el.height);
        const scale = Math.min(el.width / bmp.width, el.height / bmp.height);
        const w = bmp.width * scale;
        const h = bmp.height * scale;
        ctx.drawImage(bmp, (el.width - w) / 2, (el.height - h) / 2, w, h);
        bmp.close();
      })
      .catch((error: unknown) => {
        if (!(error instanceof ThumbnailCancelled)) {
          /* thumbnail is decorative; real failures stay silent too */
        }
      });

    return () => {
      cancelled = true;
      thumbnails.cancel(key);
    };
  });
</script>

<canvas bind:this={canvas} style="width:{width}px;height:{height}px"></canvas>
