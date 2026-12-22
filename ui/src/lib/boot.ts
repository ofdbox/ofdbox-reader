/**
 * The boot overlay declared in `index.html`.
 *
 * The engine is a few megabytes, so the page shows a progress bar before the app can mount.
 * The overlay lives in the HTML (not in the Svelte app) so it is painted before any script
 * runs; this module only updates and removes it.
 */

import { strings } from './strings';

interface Elements {
  root: HTMLElement | null;
  hint: HTMLElement | null;
  fill: HTMLElement | null;
  percent: HTMLElement | null;
}

function elements(): Elements {
  return {
    root: document.getElementById('boot'),
    hint: document.getElementById('boot-hint'),
    fill: document.getElementById('boot-fill'),
    percent: document.getElementById('boot-pct')
  };
}

/** Restores the localized idle message after the app module has resolved the preference. */
export function setBootIdle(): void {
  const { hint } = elements();
  if (hint) hint.textContent = strings.loadingEngine;
}

/** Reports how much of the engine has been downloaded. */
export function reportEngineProgress(loaded: number, total: number): void {
  const { hint, fill, percent } = elements();
  const mib = (bytes: number) => (bytes / (1024 * 1024)).toFixed(1);
  if (total > 0) {
    const ratio = Math.min(1, loaded / total);
    if (fill) fill.style.width = `${Math.round(ratio * 100)}%`;
    if (percent) percent.textContent = `${Math.round(ratio * 100)}%`;
    if (hint) hint.textContent = strings.engineProgress(mib(loaded), mib(total));
  } else {
    // No content length (chunked response): show bytes only, keep the bar indeterminate.
    if (fill) fill.style.width = '100%';
    if (percent) percent.textContent = '';
    if (hint) hint.textContent = strings.engineProgressUnknown(mib(loaded));
  }
}

/** Switches the overlay to "starting" once the bytes are in. */
export function reportEngineReady(): void {
  const { hint, fill, percent } = elements();
  if (hint) hint.textContent = strings.starting;
  if (fill) fill.style.width = '100%';
  if (percent) percent.textContent = '100%';
}

/** Removes the overlay once the app has rendered. */
export function hideBootOverlay(): void {
  const { root } = elements();
  if (!root) return;
  root.classList.add('boot-done');
  window.setTimeout(() => root.remove(), 250);
}
