/**
 * Thumbnail scheduler: one render at a time, newest request first, stale requests dropped.
 *
 * The wasm engine rasterizes synchronously, so a burst of requests (a fast scroll across a
 * 1658-page document) would otherwise queue stale pages ahead of the ones now on screen.
 * Requests are cancelled by the component that asked for them and skipped if they reach the
 * front of the queue after that; the queue is drained LIFO, so the viewport the user is
 * looking at now renders first.
 */

export class ThumbnailCancelled extends Error {
  constructor() {
    super('thumbnail request cancelled');
    this.name = 'ThumbnailCancelled';
  }
}

interface ThumbnailTask {
  key: string;
  seq: number;
  priority: number;
  cancelled: boolean;
  start: () => Promise<ImageBitmap>;
  resolve: (bitmap: ImageBitmap) => void;
  reject: (error: unknown) => void;
}

function nextFrame(): Promise<void> {
  return new Promise((resolve) => {
    let settled = false;
    const done = () => {
      if (settled) return;
      settled = true;
      resolve();
    };
    // A hidden or occluded webview throttles (or pauses) rAF, which would stall the whole
    // queue while tiles keep rendering; the timer guarantees progress either way.
    const timer = setTimeout(done, 50);
    if (typeof requestAnimationFrame === 'function') {
      requestAnimationFrame(() => {
        clearTimeout(timer);
        done();
      });
    }
  });
}

export class ThumbnailScheduler {
  private queue: ThumbnailTask[] = [];
  private nextSeq = 0;
  private running = false;

  constructor(private readonly limit = 256) {}

  /** Queue a render for `key`; a pending request with the same key is superseded.
   *
   *  Higher `priority` renders first (the current page passes 1), then newest request first.
   */
  request(key: string, start: () => Promise<ImageBitmap>, priority = 0): Promise<ImageBitmap> {
    const previous = this.queue.findIndex((task) => task.key === key);
    if (previous >= 0) {
      const [superseded] = this.queue.splice(previous, 1);
      superseded.cancelled = true;
      superseded.reject(new ThumbnailCancelled());
    }
    if (this.queue.length >= this.limit) {
      const stale = this.queue.findIndex((task) => task.cancelled);
      const dropped = stale >= 0 ? this.queue.splice(stale, 1)[0] : this.queue.shift();
      if (dropped) {
        dropped.cancelled = true;
        dropped.reject(new ThumbnailCancelled());
      }
    }
    const promise = new Promise<ImageBitmap>((resolve, reject) => {
      this.queue.push({
        key,
        seq: this.nextSeq++,
        priority,
        cancelled: false,
        start,
        resolve,
        reject
      });
    });
    void this.pump();
    return promise;
  }

  /** Drop a queued request; a render already running cannot be interrupted. */
  cancel(key: string): void {
    const index = this.queue.findIndex((task) => task.key === key);
    if (index < 0) return;
    const [task] = this.queue.splice(index, 1);
    task.cancelled = true;
    task.reject(new ThumbnailCancelled());
  }

  /** Queued requests, for tests and diagnostics. */
  get size(): number {
    return this.queue.length;
  }

  private async pump(): Promise<void> {
    if (this.running) return;
    this.running = true;
    try {
      while (this.queue.length > 0) {
        // Let the UI paint first: requests that arrive during the frame (a fast scroll) are
        // newer than everything queued now, and the viewport the user is looking at wins.
        await nextFrame();
        let best = -1;
        for (let index = 0; index < this.queue.length; index += 1) {
          const task = this.queue[index];
          if (task.cancelled) continue;
          if (best < 0) {
            best = index;
            continue;
          }
          const current = this.queue[best];
          if (
            task.priority > current.priority ||
            // Equal priority keeps request order, so the top of the viewport renders first.
            (task.priority === current.priority && task.seq < current.seq)
          ) {
            best = index;
          }
        }
        if (best < 0) {
          this.queue = [];
          break;
        }
        const [task] = this.queue.splice(best, 1);
        if (task.cancelled) {
          task.reject(new ThumbnailCancelled());
          continue;
        }
        try {
          task.resolve(await task.start());
        } catch (error) {
          task.reject(error);
        }
      }
    } finally {
      this.running = false;
    }
  }
}

/** Shared scheduler: thumbnails are small and independent, one queue is enough. */
export const thumbnails = new ThumbnailScheduler();

/**
 * Rendered thumbnail cache.
 *
 * Cells mount and unmount as the panel scrolls, and cancelling their queued work made some
 * thumbnails never render. Renders are completed regardless and kept here (small LRU), so a
 * remount paints instantly instead of queueing again.
 */
const CACHE_LIMIT = 32;
const cache = new Map<string, ImageBitmap>();

export function cachedThumbnail(key: string): ImageBitmap | undefined {
  const bitmap = cache.get(key);
  if (bitmap) {
    // Refresh the LRU position.
    cache.delete(key);
    cache.set(key, bitmap);
  }
  return bitmap;
}

export function storeThumbnail(key: string, bitmap: ImageBitmap): void {
  const existing = cache.get(key);
  if (existing && existing !== bitmap) existing.close();
  cache.delete(key);
  cache.set(key, bitmap);
  while (cache.size > CACHE_LIMIT) {
    const oldest = cache.keys().next();
    if (oldest.done) break;
    const evicted = cache.get(oldest.value);
    cache.delete(oldest.value);
    evicted?.close();
  }
}

export function clearThumbnailCache(): void {
  for (const bitmap of cache.values()) bitmap.close();
  cache.clear();
}
