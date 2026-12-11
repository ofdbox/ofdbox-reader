/**
 * Timing probe for the open path.
 *
 * Enabled with `?debug=1`: every stage of opening a document prints its cost into a corner
 * overlay, because "the first open is slow" needs numbers rather than guesses.
 */
const enabled = new URLSearchParams(window.location.search).get('debug') === '1';

let panel: HTMLElement | null = null;

export function perfMark(label: string, ms: number): void {
  if (!enabled) return;
  if (!panel) {
    panel = document.createElement('pre');
    panel.id = 'perf-panel';
    panel.style.cssText =
      'position:fixed;left:8px;bottom:8px;z-index:99999;margin:0;padding:6px 8px;' +
      'background:rgba(0,0,0,.78);color:#9fe;font:11px/1.45 monospace;border-radius:6px;' +
      'pointer-events:none;white-space:pre';
    document.body.appendChild(panel);
  }
  panel.textContent += `${label} ${Math.round(ms)}ms\n`;
  console.info('[perf]', label, Math.round(ms), 'ms');
}

/** Clears the overlay, so each open starts from a clean list. */
export function perfReset(): void {
  if (panel) panel.textContent = '';
}
