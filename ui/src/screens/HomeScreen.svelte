<script lang="ts">
  import { onMount } from 'svelte';
  import Icon from '../lib/Icon.svelte';
  import Sheet from '../components/Sheet.svelte';
  import TitleBar from '../components/TitleBar.svelte';
  import PasswordSheet from '../components/PasswordSheet.svelte';
  import SettingsPanel from '../panels/SettingsPanel.svelte';
  import { app, addRecent, clearRecents, loadBookmarks, reader, recents, removeRecent, showToast } from '../lib/state.svelte';
  import { strings } from '../lib/strings';
  import { displayNameOf, formatOpenedAt, sourceLabelOf } from '../lib/format';
  import { ensureCjkFonts, primeLocalFonts } from '../lib/fonts';
  import { perfMark, perfReset } from '../lib/perf';
  import { isPasswordError } from '../lib/port';
  import { uiLog } from '../lib/ui-log';
  import type { ReaderPort } from '../lib/port';

  interface Props {
    port: ReaderPort;
    /** Desktop layout: the hero and the recent list sit side by side. */
    wide?: boolean;
  }

  const { port, wide = false }: Props = $props();

  let picker = $state<HTMLInputElement | null>(null);
  let busy = $state(false);
  /** Last step of the open flow; shown under the button so a screenshot says where it stopped. */
  let step = $state('');
  /** Pending open that needs a password: a picked File (browser) or a path (native shell). */
  let locked = $state<{ file: File } | { path: string } | null>(null);
  let passwordOpen = $state(false);
  let passwordWrong = $state(false);

  function pick(): void {
    if (port.openPath) {
      // A rejected dialog used to disappear into an unhandled rejection: the home screen
      // looked unresponsive with no message at all.
      void pickNative().catch((error) => {
        showToast(error instanceof Error ? error.message : strings.loadFailed);
      });
      return;
    }
    picker?.click();
  }

  /** Native shell: the file dialog returns a path, the engine reads it. */
  async function pickNative(): Promise<void> {
    const { pickNativeDocument } = await import('../engine/native-port');
    step = strings.waitingForPicker;
    uiLog('open: waiting for the picker');
    const path = await pickNativeDocument();
    if (!path) {
      step = strings.noFilePicked;
      uiLog('open: nothing picked');
      return;
    }
    step = strings.filePickedReading;
    uiLog(`open: picked ${path}`);
    busy = true;
    try {
      await openPath(path);
      step = '';
    } catch (error) {
      if (isPasswordError(error)) {
        locked = { path };
        passwordWrong = error.code === 'password-invalid';
        passwordOpen = true;
      } else {
        // A picker URI stops working once the process restarts, so drop the stale entry
        // instead of leaving a row that can never open again.
        if (path.startsWith('content://')) {
          removeRecent(path);
          showToast(strings.reopenFailed);
        } else {
          showToast(error instanceof Error ? error.message : strings.loadFailed);
        }
      }
    } finally {
      busy = false;
    }
  }

  /** The engine echoes the URI back as `document` when it cannot read a file name. */
  function cleanEngineName(name: string | undefined): string | null {
    if (!name) return null;
    const trimmed = name.trim();
    if (!trimmed || trimmed === 'document' || !trimmed.includes('.')) return null;
    return trimmed;
  }

  /**
   * Desktop opens PPTX decks as one fitted slide per page; every other document (and
   * every document on mobile) resets to the continuous fit-width default, so a previous
   * PPTX or a manual single-page choice cannot leak into the next open.
   */
  function applyDefaultView(name: string): void {
    const format = name.split('.').pop()?.toLowerCase() ?? '';
    const desktopSlides = wide && format === 'pptx';
    reader.continuous = !desktopSlides;
    reader.fit = desktopSlides ? 'page' : 'width';
  }

  function finishOpen(
    info: Awaited<ReturnType<ReaderPort['open']>>,
    name: string,
    path: string,
    size: number,
    source?: string
  ): void {
    reader.doc = info;
    reader.page = 0;
    applyDefaultView(name);
    reader.query = '';
    reader.hits = [];
    loadBookmarks();
    addRecent({ name, dir: sourceLabelOf(source ?? path), path, size });
    app.screen = 'reader';
  }

  /** Native: open by path and switch to the reader. */
  async function openPath(
    path: string,
    password?: string,
    persisted = false,
    knownName?: string
  ): Promise<void> {
    if (!port.openPath) throw new Error('native port missing');
    // The same rule as the byte path: the faces go in first, so the one layout the open runs
    // already uses the final metrics.
    const format = path.split('.').pop()?.toLowerCase() ?? '';
    const systemFaces =
      format === 'ofd' || format === 'docx' || format === 'pptx' || format === 'md' || format === 'markdown';
    if ((port.setFonts || port.applyFonts) && systemFaces) {
      try {
        step = strings.fontProgressPercent(0);
        const fontsStarted = performance.now();
        await ensureCjkFonts(
          port,
          (loaded, total) => {
            step =
              total > 0
                ? strings.fontProgressPercent(Math.round((loaded / total) * 100))
                : strings.fontProgressSize((loaded / 1048576).toFixed(1));
          },
          { only: 'fallback' }
        );
        perfMark('fonts', performance.now() - fontsStarted);
      } catch {
        showToast(strings.fontLoadFailed);
      }
    }
    step = strings.parsingDocument;
    const info = await port.openPath(path, password, persisted);
    // Android hands over a content:// URI; only some providers put a readable name in it.
    // A recent entry knows its name; the copy the shell keeps would otherwise title it.
    const name =
      knownName ?? displayNameOf(path) ?? cleanEngineName(info.name) ?? strings.documentFallback;
    // Content URIs only stay readable for this process, so the shell copies them into app
    // storage and answers with the copy; the recent entry must point at that copy.
    finishOpen(info, name, info.path ?? path, 0, path);
  }

  /** Browser: open the picked file through bytes. */
  async function openFile(file: File, password?: string): Promise<void> {
    perfReset();
    step = strings.readingFile;
    let started = performance.now();
    const bytes = await file.arrayBuffer();
    perfMark('file read', performance.now() - started);
    // A flow document is laid out once, when it is opened, and its pages do not move afterwards.
    // The faces therefore have to be in place BEFORE the open: applying them to an open document
    // would lay it out a second time and shift every page.
    const format = file.name.split('.').pop()?.toLowerCase() ?? '';
    // OFD packages name the system faces without embedding them, so the format is trusted here;
    // a PDF usually embeds what it needs and keeps the engine's own report as its only cue.
    const systemFaces =
      format === 'ofd' || format === 'docx' || format === 'pptx' || format === 'md' || format === 'markdown';
    if ((port.setFonts || port.applyFonts) && systemFaces) {
      try {
        step = strings.fontProgressPercent(0);
        const fontsStarted = performance.now();
        await ensureCjkFonts(
          port,
          (loaded, total) => {
            step =
              total > 0
                ? strings.fontProgressPercent(Math.round((loaded / total) * 100))
                : strings.fontProgressSize((loaded / 1048576).toFixed(1));
          },
          { only: 'fallback' }
        );
        perfMark('fonts', performance.now() - fontsStarted);
      } catch {
        showToast(strings.fontLoadFailed);
      }
    }
    step = strings.parsingDocument;
    started = performance.now();
    const info = await port.open({ name: file.name, bytes, password });
    perfMark('engine open', performance.now() - started);
    const path = (file as File & { path?: string }).path ?? file.name;
    finishOpen(info, file.name, path, file.size);
  }

  async function onPicked(event: Event): Promise<void> {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    await openPickedFile(file);
  }

  /** Shared open path for the picker, drag and drop, and the native dialog. */
  async function openPickedFile(file: File): Promise<void> {
    // The browser only allows the local font query during a user gesture, so start it before
    // any await; the faces it returns save the download when the machine already has them.
    primeLocalFonts();
    busy = true;
    try {
      await openFile(file);
    } catch (error) {
      if (isPasswordError(error)) {
        locked = { file };
        passwordWrong = error.code === 'password-invalid';
        passwordOpen = true;
      } else {
        showToast(error instanceof Error ? error.message : strings.loadFailed);
      }
    } finally {
      busy = false;
      step = '';
    }
  }

  function onDragOver(event: DragEvent): void {
    event.preventDefault();
  }

  function onDrop(event: DragEvent): void {
    event.preventDefault();
    const file = event.dataTransfer?.files?.[0];
    if (file) void openPickedFile(file);
  }

  /** Opens a document another app handed over; the shell sets it after polling. */
  $effect(() => {
    const path = app.pendingOpen;
    if (!path || busy) return;
    app.pendingOpen = null;
    step = strings.openingExternalFile;
    busy = true;
    void openPath(path)
      .then(() => {
        step = '';
      })
      .catch((error) => {
        step = '';
        showToast(error instanceof Error ? error.message : strings.loadFailed);
      })
      .finally(() => {
        busy = false;
      });
  });

  // Tauri intercepts HTML5 drags (dragDropEnabled), so files arrive through its own event.
  onMount(() => {
    // The desktop menu's 打开… switches to this screen and then asks for the picker.
    const onOpenRequest = () => pick();
    window.addEventListener('ofdbox:open', onOpenRequest);
    if (!port.openPath) {
      return () => window.removeEventListener('ofdbox:open', onOpenRequest);
    }
    let dispose: (() => void) | undefined;
    let cancelled = false;
    void import('@tauri-apps/api/webview').then(async ({ getCurrentWebview }) => {
      const unlisten = await getCurrentWebview().onDragDropEvent((event) => {
        if (event.payload.type !== 'drop') return;
        const path = event.payload.paths[0];
        if (!path) return;
        busy = true;
        openPath(path)
          .catch((error: unknown) => {
            if (isPasswordError(error)) {
              locked = { path };
              passwordWrong = error.code === 'password-invalid';
              passwordOpen = true;
            } else {
              showToast(error instanceof Error ? error.message : strings.loadFailed);
            }
          })
          .finally(() => {
            busy = false;
          });
      });
      if (cancelled) unlisten();
      else dispose = unlisten;
    });
    return () => {
      cancelled = true;
      dispose?.();
      window.removeEventListener('ofdbox:open', onOpenRequest);
    };
  });

  async function submitPassword(password: string): Promise<void> {
    if (!locked) return;
    busy = true;
    passwordWrong = false;
    try {
      if ('file' in locked) await openFile(locked.file, password);
      else await openPath(locked.path, password);
      passwordOpen = false;
      locked = null;
    } catch (error) {
      if (isPasswordError(error)) {
        passwordWrong = true;
      } else {
        passwordOpen = false;
        locked = null;
        showToast(error instanceof Error ? error.message : strings.loadFailed);
      }
    } finally {
      busy = false;
    }
  }

  /** Clearing the list also drops the cached copies it points at. */
  async function clearRecentList(): Promise<void> {
    try {
      await port.clearOpenedCache?.();
    } catch {
      // A failed cleanup must not keep the list around.
    }
    clearRecents();
  }

  function cancelPassword(): void {
    passwordOpen = false;
    locked = null;
    passwordWrong = false;
  }

  async function openRecent(path: string, name: string, size: number): Promise<void> {
    busy = true;
    try {
      if (port.openPath) {
        // Native shell: the path is a real filesystem path, so the entry reopens directly.
        await openPath(path, undefined, false, name);
        return;
      }
      // The browser build cannot reopen a path without a file handle; ask again instead.
      const info = await port.open({ name, bytes: new ArrayBuffer(Math.max(1, size)) });
      reader.doc = info;
      reader.page = 0;
      applyDefaultView(name);
      loadBookmarks();
      addRecent({ name, dir: sourceLabelOf(path), path, size });
      app.screen = 'reader';
    } catch (error) {
      if (isPasswordError(error)) {
        locked = { path };
        passwordWrong = error.code === 'password-invalid';
        passwordOpen = true;
      } else {
        // A picker URI stops working once the process restarts, so drop the stale entry
        // instead of leaving a row that can never open again.
        if (path.startsWith('content://')) {
          removeRecent(path);
          showToast(strings.reopenFailed);
        } else {
          showToast(error instanceof Error ? error.message : strings.loadFailed);
        }
      }
    } finally {
      busy = false;
    }
  }
</script>

{#if wide}
  <TitleBar onsettings={() => (app.sheet = 'settings')} />
{:else}
  <header class="head">
    <span class="mark"><Icon name="file" size={14} /></span>
    <h1>{strings.appName}</h1>
    <button class="icon-btn" onclick={() => (app.sheet = 'settings')} aria-label={strings.settings}>
      <Icon name="settings" size={19} />
    </button>
  </header>
{/if}

<div
  class="body"
  class:wide
  role="region"
  aria-label={strings.documentListAria}
  ondragover={onDragOver}
  ondrop={onDrop}
>
  <section class="hero">
    <span class="big-mark"><Icon name="file" size={30} /></span>
    <h2>{strings.homeTitle}</h2>
    <p>{strings.homeSubtitle}</p>
    <button class="open-btn" onclick={pick} disabled={busy}>
      <Icon name="folder" size={16} />
      {busy ? strings.opening : strings.openDocument}
    </button>
    {#if step && !busy}
      <p class="step">{step}</p>
    {/if}
  </section>

  {#if busy}
    <div class="busy-overlay" role="status" aria-live="polite">
      <div class="busy-card">
        <span class="busy-spinner"></span>
        <span class="busy-text">{step || strings.openingDocument}</span>
      </div>
    </div>
  {/if}

  <section class="recent">
    <div class="recent-head">
      <h3>{strings.recent}</h3>
      {#if recents.items.length > 0}
        <button class="clear" onclick={clearRecentList}>{strings.clear}</button>
      {/if}
    </div>
    <ul>
      {#each recents.items as item, index (item.path)}
        <li>
          <button class="row" class:first={index === 0} onclick={() => void openRecent(item.path, item.name, item.size)}>
            <span class="chip"><Icon name="file" size={16} /></span>
            <span class="info">
              <span class="name">{item.name}</span>
              <span class="dir">{item.dir}</span>
            </span>
            <span class="when">{formatOpenedAt(item.openedAt)}</span>
          </button>
        </li>
      {/each}
    </ul>
  </section>
</div>

<input
  bind:this={picker}
  class="picker"
  type="file"
  accept=".ofd,.pdf,.docx,.pptx,.md,.markdown"
  onchange={onPicked}
/>

<Sheet open={app.sheet === 'settings'} onClose={() => (app.sheet = null)}>
  <SettingsPanel {port} />
</Sheet>

<PasswordSheet
  open={passwordOpen}
  wrong={passwordWrong}
  {busy}
  onSubmit={submitPassword}
  onCancel={cancelPassword}
/>

<style>
  .busy-overlay {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    background: color-mix(in srgb, var(--bg) 72%, transparent);
    backdrop-filter: blur(2px);
    z-index: 30;
  }

  .busy-card {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 14px 18px;
    border-radius: 14px;
    background: var(--surface);
    box-shadow: var(--shadow-page);
    font-size: 13px;
  }

  .busy-spinner {
    width: 16px;
    height: 16px;
    border-radius: 50%;
    border: 2px solid color-mix(in srgb, currentColor 25%, transparent);
    border-top-color: currentColor;
    animation: busy-spin 0.8s linear infinite;
  }

  @keyframes busy-spin {
    to {
      transform: rotate(360deg);
    }
  }

  .step {
    margin: 10px 0 0;
    font-size: 12px;
    opacity: 0.65;
    text-align: center;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 9px;
    flex: none;
    height: calc(56px + var(--inset-top));
    padding: var(--inset-top) 16px 0;
  }

  .mark {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 26px;
    height: 26px;
    border-radius: 8px;
    background: var(--brand);
    color: #fff;
  }

  h1 {
    flex: 1 1 auto;
    margin: 0;
    font-size: 14px;
    font-weight: 600;
    color: var(--ink);
  }

  .body {
    position: relative;
    flex: 1 1 auto;
    overflow: auto;
    padding: 16px 20px 0;
    -webkit-overflow-scrolling: touch;
  }

  /* Desktop: hero and recents side by side, centred in a readable column. */
  .body.wide {
    display: grid;
    grid-template-columns: minmax(300px, 400px) minmax(0, 1fr);
    gap: 48px;
    align-items: start;
    width: 100%;
    max-width: 1120px;
    margin: 0 auto;
    padding: 40px 40px 0;
    box-sizing: border-box;
  }

  .body.wide .hero {
    align-items: flex-start;
    padding-top: 8px;
    text-align: left;
  }

  .body.wide .hero p {
    text-align: left;
  }

  .body.wide .open-btn {
    align-self: stretch;
  }

  .hero {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 10px;
    padding: 18px 0 22px;
  }

  .big-mark {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 64px;
    height: 64px;
    border-radius: 18px;
    background: var(--brand);
    color: #fff;
    box-shadow: var(--shadow-mark);
  }

  h2 {
    margin: 0;
    font-size: 18px;
    font-weight: 700;
    color: var(--ink);
  }

  .hero p {
    margin: 0;
    font-size: 10.5px;
    line-height: 1.4;
    text-align: center;
    color: var(--muted-2);
  }

  .open-btn {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    width: 100%;
    height: 44px;
    margin-top: 4px;
    border-radius: var(--r-btn);
    background: var(--brand);
    color: #fff;
    font-size: 13px;
    font-weight: 600;
  }

  .open-btn:disabled {
    opacity: 0.7;
  }

  .recent-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    height: 30px;
  }

  h3 {
    margin: 0;
    font-size: 12px;
    font-weight: 600;
    color: var(--ink);
  }

  .clear {
    font-size: 10.5px;
    color: var(--muted-2);
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .row {
    display: flex;
    align-items: center;
    gap: 12px;
    width: 100%;
    height: 58px;
    padding: 0 10px;
    border-radius: var(--r-card);
    text-align: left;
  }

  .row.first {
    background: var(--surface-2);
  }

  .row:hover {
    background: var(--surface-2);
  }

  .chip {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
    width: 34px;
    height: 34px;
    border-radius: var(--r-chip);
    background: var(--brand-soft);
    color: var(--brand);
  }

  .info {
    display: flex;
    flex-direction: column;
    gap: 2px;
    flex: 1 1 auto;
    min-width: 0;
  }

  .name {
    overflow: hidden;
    font-size: 12.5px;
    font-weight: 500;
    color: var(--ink);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .dir {
    overflow: hidden;
    font-family: 'Inter', var(--font-ui);
    font-size: 10px;
    color: var(--muted-2);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .when {
    flex: none;
    font-size: 9.5px;
    color: var(--muted-2);
  }

  .picker {
    display: none;
  }
</style>
