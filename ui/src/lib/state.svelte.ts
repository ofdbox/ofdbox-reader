/**
 * App-level UI state. Svelte 5 runes in a `.svelte.ts` module: every component
 * imports the same proxies, so there is no store boilerplate.
 */

import type { DocInfo, ReaderPort, SearchHit } from './port';
import type { ShellPreference } from './shell';

const RECENTS_KEY = 'ofdbox.reader.recents.v1';
const THEME_KEY = 'ofdbox.reader.theme.v1';
const BOOKMARKS_KEY = 'ofdbox.reader.bookmarks.v1';
const SHELL_PREFERENCE_KEY = 'ofdbox.reader.shell.v1';

export type Screen = 'home' | 'reader';
export type SheetKind = null | 'drawer' | 'attachments' | 'more' | 'search' | 'settings' | 'info';
export type BrowseTab = 'thumbs' | 'outline' | 'attachments' | 'bookmarks';

export interface RecentEntry {
  /** Display name (file name). */
  name: string;
  /** Folder shown under the name. */
  dir: string;
  /** Full path (or the picked file name in the browser build). */
  path: string;
  /** Bytes, when known. */
  size: number;
  /** Epoch milliseconds. */
  openedAt: number;
}

/** Seed list matching the design's home screen. */
const SEED: RecentEntry[] = [
  { name: '2026年度工作报告.ofd', dir: 'D:\\Documents\\OFD', path: 'D:\\Documents\\OFD\\2026年度工作报告.ofd', size: 4_300_000, openedAt: Date.now() - 5 * 60_000 },
  { name: '电子签章技术规范.pdf', dir: 'D:\\标准\\GM-T 0031', path: 'D:\\标准\\GM-T 0031\\电子签章技术规范.pdf', size: 8_100_000, openedAt: Date.now() - 86_400_000 },
  { name: '项目验收材料.docx', dir: 'D:\\项目\\2026', path: 'D:\\项目\\2026\\项目验收材料.docx', size: 1_200_000, openedAt: Date.now() - 25 * 86_400_000 },
  { name: 'README.md', dir: 'D:\\OFDBox-Workspace', path: 'D:\\OFDBox-Workspace\\README.md', size: 18_000, openedAt: Date.now() - 32 * 86_400_000 }
];

function loadRecents(): RecentEntry[] {
  try {
    const raw = localStorage.getItem(RECENTS_KEY);
    if (!raw) return SEED;
    const parsed = JSON.parse(raw) as RecentEntry[];
    return Array.isArray(parsed) && parsed.length > 0 ? parsed : SEED;
  } catch {
    return SEED;
  }
}

function persistRecents(items: RecentEntry[]): void {
  try {
    localStorage.setItem(RECENTS_KEY, JSON.stringify(items.slice(0, 20)));
  } catch {
    // Storage can be unavailable (private mode, native asset protocol); the UI keeps working.
  }
}

function loadTheme(): 'light' | 'dark' {
  try {
    const stored = localStorage.getItem(THEME_KEY);
    if (stored === 'dark' || stored === 'light') return stored;
  } catch {
    // ignore
  }
  return 'light';
}

function loadShellPreference(): ShellPreference {
  try {
    const stored = localStorage.getItem(SHELL_PREFERENCE_KEY);
    if (stored === 'auto' || stored === 'desktop' || stored === 'mobile') return stored;
  } catch {
    // ignore
  }
  return 'auto';
}

/**
 * Page-agnostic presentation hand-off. The reader owns the presentation UI; the app shell only
 * needs to know whether a back gesture belongs to the presentation and who should consume it.
 */
export const presentationBridge = {
  active: false,
  exit: null as (() => void) | null
};

export const app = $state({
  screen: 'home' as Screen,
  sheet: null as SheetKind,
  browseTab: 'thumbs' as BrowseTab,
  theme: loadTheme(),
  toast: '' as string,
  /** Web only: automatic user-agent choice, or an explicit desktop/mobile override. */
  shellPreference: loadShellPreference(),
  /** Desktop: hide the left rail for a distraction-free read. */
  railHidden: false,
  /**
   * Document handed over by another app ("Open with"), waiting for the home screen to open
   * it. Set by the shell poll so it also works while the reader is on screen.
   */
  pendingOpen: null as string | null
});

/**
 * Render settings shared by the desktop dialog and the mobile settings sheet. The render backend
 * applies to the next document; the selection is persisted so the native engine can restore it
 * before the first document opens.
 */
export type CompressionLevel = 'off' | 'safe' | 'balanced' | 'aggressive';
export type RenderBackend = 'gpu' | 'cpu';

const RENDER_BACKEND_KEY = 'ofdbox.reader.render-backend.v1';

function loadRenderBackend(): RenderBackend {
  try {
    const stored = localStorage.getItem(RENDER_BACKEND_KEY);
    if (stored === 'gpu' || stored === 'cpu') return stored;
  } catch {
    // Storage can be unavailable; CPU rendering works on every target.
  }
  return 'cpu';
}

export const settings = $state({
  compression: 'safe' as CompressionLevel,
  backend: loadRenderBackend() as RenderBackend
});

export function setRenderBackendPreference(backend: RenderBackend): void {
  settings.backend = backend;
  try {
    localStorage.setItem(RENDER_BACKEND_KEY, backend);
  } catch {
    // The current session still uses the selected backend.
  }
}

/** Restore the persisted native render backend before the first document is opened. */
export async function restoreRenderBackend(port: ReaderPort): Promise<void> {
  const { renderOptions, setRenderOptions } = port;
  if (port.kind !== 'native' || !renderOptions || !setRenderOptions) return;
  try {
    const current = await renderOptions.call(port);
    if (current.backend === settings.backend) return;
    await setRenderOptions.call(port, { compact: current.compact, backend: settings.backend });
  } catch (error) {
    console.warn('[reader] could not restore the saved render backend', error);
  }
}

export const reader = $state({
  doc: null as DocInfo | null,
  page: 0,
  zoom: 1,
  /** How zoom follows the viewport: fit width, fit page, or a manual zoom. */
  fit: 'width' as 'width' | 'page' | 'custom',
  /** Continuous scrolling (default) vs one page at a time. */
  continuous: true,
  /** Desktop two-page spread. */
  spread: false,
  /** Bumped when the engine content changes without a new document (e.g. compaction). */
  reloadToken: 0,
  query: '',
  hits: [] as SearchHit[],
  searching: false,
  bookmarks: [] as number[]
});

export const recents = $state({ items: loadRecents() });

export function applyTheme(): void {
  document.documentElement.dataset.theme = app.theme;
}

export function setTheme(theme: 'light' | 'dark'): void {
  app.theme = theme;
  try {
    localStorage.setItem(THEME_KEY, theme);
  } catch {
    // ignore
  }
  applyTheme();
}

export function toggleTheme(): void {
  setTheme(app.theme === 'dark' ? 'light' : 'dark');
}

/** Web only: persist the user's shell override. Native builds ignore this preference. */
export function setShellPreference(preference: ShellPreference): void {
  if (app.shellPreference === preference) return;
  app.shellPreference = preference;
  try {
    localStorage.setItem(SHELL_PREFERENCE_KEY, preference);
  } catch {
    // Storage can be unavailable; the current session still uses the new value.
  }
  // Switching shells replaces the settings surface, so leave the open overlay behind.
  app.sheet = null;
}

export function addRecent(entry: Omit<RecentEntry, 'openedAt'>): void {
  const next = [{ ...entry, openedAt: Date.now() }, ...recents.items.filter((item) => item.path !== entry.path)];
  recents.items = next;
  persistRecents(next);
}

/** Drops one entry, e.g. when its file is no longer reachable. */
export function removeRecent(path: string): void {
  const next = recents.items.filter((item) => item.path !== path);
  recents.items = next;
  persistRecents(next);
}

export function clearRecents(): void {
  recents.items = [];
  persistRecents([]);
}

export function isBookmarked(page: number): boolean {
  return reader.bookmarks.includes(page);
}

export function toggleBookmark(page: number): void {
  reader.bookmarks = isBookmarked(page)
    ? reader.bookmarks.filter((item) => item !== page)
    : [...reader.bookmarks, page].sort((a, b) => a - b);
  if (!reader.doc) return;
  try {
    const all = JSON.parse(localStorage.getItem(BOOKMARKS_KEY) ?? '{}') as Record<string, number[]>;
    all[reader.doc.name] = reader.bookmarks;
    localStorage.setItem(BOOKMARKS_KEY, JSON.stringify(all));
  } catch {
    // ignore
  }
}

export function loadBookmarks(): void {
  if (!reader.doc) return;
  try {
    const all = JSON.parse(localStorage.getItem(BOOKMARKS_KEY) ?? '{}') as Record<string, number[]>;
    reader.bookmarks = all[reader.doc.name] ?? [];
  } catch {
    reader.bookmarks = [];
  }
}

let toastTimer: number | undefined;

export function showToast(message: string): void {
  app.toast = message;
  if (toastTimer !== undefined) window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => {
    app.toast = '';
  }, 2200);
}
