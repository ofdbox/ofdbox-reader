<script lang="ts">
  import { enqueueThumbnail } from '../lib/thumbnail-queue';
  import type { ReaderPort } from '../lib/port';

  interface Props {
    port: ReaderPort;
    page: number;
    width: number;
    height: number;
  }

  const { port, page, width, height }: Props = $props();

  let canvas = $state<HTMLCanvasElement | null>(null);

  $effect(() => {
    const el = canvas;
    if (!el) return;
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    el.width = Math.round(width * dpr);
    el.height = Math.round(height * dpr);
    let cancelled = false;
    // One render at a time: the engine is synchronous, so a whole screen of thumbnails
    // would otherwise block the main thread for hundreds of milliseconds.
    enqueueThumbnail(() => port.thumbnail({ page, widthPx: el.width }))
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
      .catch(() => {
        /* thumbnail is decorative; failures are silent */
      });
    return () => {
      cancelled = true;
    };
  });
</script>

<canvas bind:this={canvas} style="width:{width}px;height:{height}px"></canvas>
