<script lang="ts">
  import BrowsePanel from '../panels/BrowsePanel.svelte';
  import { strings } from '../lib/strings';
  import type { ReaderPort } from '../lib/port';
  import type { BrowseTab } from '../lib/state.svelte';

  interface Props {
    port: ReaderPort;
    title: string;
    current: number;
    onClose: () => void;
    onPick: (page: number) => void;
  }

  const { port, title, current, onClose, onPick }: Props = $props();

  /** Navigation tabs shown in the mobile drawer; attachments stay in the more sheet. */
  const DRAWER_TABS: BrowseTab[] = ['thumbs', 'outline', 'bookmarks'];
  const DRAG_START_PX = 8;

  interface DragState {
    id: number;
    startX: number;
    startY: number;
    time: number;
    width: number;
    axis: 'x' | 'y' | null;
  }

  let dragX = $state(0);
  let dragging = $state(false);
  let drag: DragState | null = null;
  /** Swallow the click synthesized after a horizontal drag so it cannot pick a page. */
  let suppressClick = false;

  function onPointerDown(event: PointerEvent): void {
    if (event.pointerType === 'mouse' && event.button !== 0) return;
    const panel = event.currentTarget as HTMLElement;
    suppressClick = false;
    drag = {
      id: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      time: performance.now(),
      width: panel.getBoundingClientRect().width,
      axis: null
    };
  }

  function onPointerMove(event: PointerEvent): void {
    if (!drag || event.pointerId !== drag.id) return;
    const dx = event.clientX - drag.startX;
    const dy = event.clientY - drag.startY;
    if (!drag.axis) {
      if (Math.abs(dx) < DRAG_START_PX && Math.abs(dy) < DRAG_START_PX) return;
      drag.axis = Math.abs(dx) > Math.abs(dy) ? 'x' : 'y';
      if (drag.axis === 'x') {
        dragging = true;
        suppressClick = true;
        (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
      }
    }
    if (drag.axis !== 'x') return;
    // Only the leftward drag closes the drawer; rightward motion stays at rest.
    dragX = Math.min(0, dx);
  }

  function finishPointer(event: PointerEvent, cancelled: boolean): void {
    if (!drag || event.pointerId !== drag.id) return;
    const state = drag;
    drag = null;
    if (state.axis !== 'x') return;
    const panel = event.currentTarget as HTMLElement;
    if (panel.hasPointerCapture?.(event.pointerId)) panel.releasePointerCapture(event.pointerId);
    const elapsed = Math.max(1, performance.now() - state.time);
    const velocity = (event.clientX - state.startX) / elapsed;
    const passed =
      !cancelled &&
      (dragX <= -state.width * 0.25 || (velocity < -0.35 && dragX < -DRAG_START_PX));
    dragging = false;
    dragX = 0;
    if (passed) onClose();
  }

  function onClickCapture(event: MouseEvent): void {
    if (!suppressClick) return;
    suppressClick = false;
    event.preventDefault();
    event.stopPropagation();
  }
</script>

<div class="layer">
  <div class="scrim" role="presentation" onclick={onClose}></div>
  <dialog
    open
    class="drawer"
    class:dragging
    aria-modal="true"
    aria-label={strings.browse}
    style="transform: translateX({dragX}px)"
    onpointerdown={onPointerDown}
    onpointermove={onPointerMove}
    onpointerup={(event) => finishPointer(event, false)}
    onpointercancel={(event) => finishPointer(event, true)}
    onclickcapture={onClickCapture}
  >
    <div class="drawer-head">
      <span class="doc-title" title={title}>{title}</span>
    </div>
    <div class="drawer-content">
      <BrowsePanel {port} {current} onPick={onPick} allowedTabs={DRAWER_TABS} revealCurrent />
    </div>
  </dialog>
</div>

<style>
  .layer {
    position: absolute;
    top: var(--inset-top);
    right: 0;
    bottom: 0;
    left: 0;
    z-index: 40;
  }

  .scrim {
    position: absolute;
    inset: 0;
    background: var(--scrim);
    animation: drawer-fade 160ms ease backwards;
  }

  .drawer {
    position: absolute;
    top: 0;
    bottom: 0;
    left: 0;
    display: flex;
    flex-direction: column;
    width: 84%;
    max-width: 344px;
    height: auto;
    max-height: none;
    margin: 0;
    padding: 0;
    border: 0;
    overflow: hidden;
    background: var(--bg);
    color: inherit;
    border-radius: 0 16px 16px 0;
    box-shadow: var(--shadow-drawer);
    transition: transform 180ms ease;
    animation: drawer-in 220ms cubic-bezier(0.22, 0.9, 0.28, 1) backwards;
    touch-action: pan-y;
    user-select: none;
  }

  .drawer.dragging {
    transition: none;
    animation: none;
  }

  .drawer-head {
    display: flex;
    flex: none;
    align-items: center;
    height: 52px;
    padding: 0 16px;
    overflow: hidden;
  }

  .doc-title {
    overflow: hidden;
    font-size: 12.5px;
    font-weight: 600;
    line-height: 1.4;
    color: var(--ink);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .drawer-content {
    display: flex;
    flex: 1 1 auto;
    flex-direction: column;
    min-height: 0;
  }

  .drawer-content :global(.panel-root) {
    flex: 1 1 auto;
    height: auto;
    min-height: 0;
  }

  /* Cells are narrower than the drawer's thumbnails: scale previews without cropping. */
  .drawer-content :global(.frame canvas) {
    width: 100% !important;
    height: auto !important;
  }

  @keyframes drawer-in {
    from {
      transform: translateX(-100%);
    }
    to {
      transform: translateX(0);
    }
  }

  @keyframes drawer-fade {
    from {
      opacity: 0;
    }
    to {
      opacity: 1;
    }
  }
</style>
