/**
 * Serial queue for thumbnail renders.
 *
 * The wasm engine rasterizes synchronously, so requesting every visible thumbnail at once
 * blocks the main thread for the whole batch. The queue renders one at a time and yields a
 * frame in between, so scrolling and the sheet animation stay responsive.
 */

let tail: Promise<void> = Promise.resolve();

/** Queue `task`; resolves with its result after the previous task and one animation frame. */
export function enqueueThumbnail<T>(task: () => Promise<T>): Promise<T> {
  const start = tail.then(
    () =>
      new Promise<void>((resolve) => {
        if (typeof requestAnimationFrame === 'function') requestAnimationFrame(() => resolve());
        else setTimeout(resolve, 0);
      })
  );
  const run = start.then(task);
  tail = run.then(
    () => undefined,
    () => undefined
  );
  return run;
}
