<script lang="ts">
  import type { Menu, MenuItem } from '../lib/menu';

  interface Props {
    menus: Menu[];
  }

  const { menus }: Props = $props();

  let open = $state<number | null>(null);

  function toggle(index: number): void {
    open = open === index ? null : index;
  }

  function run(item: MenuItem): void {
    if (item.disabled) return;
    open = null;
    item.action();
  }

  $effect(() => {
    if (open === null) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as HTMLElement | null;
      if (target?.closest('.menu')) return;
      open = null;
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') open = null;
    };
    window.addEventListener('pointerdown', onPointerDown);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('pointerdown', onPointerDown);
      window.removeEventListener('keydown', onKey);
    };
  });
</script>

<nav class="menu-bar">
  {#each menus as menu, index (menu.label)}
    <div class="menu">
      <button
        class="menu-title"
        class:open={open === index}
        aria-haspopup="menu"
        aria-expanded={open === index}
        onclick={() => toggle(index)}>{menu.label}</button
      >
      {#if open === index}
        <div class="menu-panel" role="menu">
          {#each menu.items as item (item.label)}
            {#if item.separated}<div class="menu-sep"></div>{/if}
            <button
              class="menu-item"
              role="menuitem"
              disabled={item.disabled}
              onclick={() => run(item)}
            >
              <span class="menu-check">{item.checked ? '✓' : ''}</span>
              <span class="menu-label">{item.label}</span>
              {#if item.shortcut}<span class="menu-key">{item.shortcut}</span>{/if}
            </button>
          {/each}
        </div>
      {/if}
    </div>
  {/each}
</nav>

<style>
  .menu-bar {
    display: flex;
    align-items: center;
    gap: 2px;
    height: 30px;
    padding: 0 8px;
    border-bottom: 1px solid var(--border);
    background: var(--surface);
  }

  .menu {
    position: relative;
  }

  .menu-title {
    height: 24px;
    padding: 0 10px;
    border-radius: 6px;
    font-size: 12px;
    color: var(--ink);
  }

  .menu-title:hover,
  .menu-title.open {
    background: var(--hover);
  }

  .menu-panel {
    position: absolute;
    top: 26px;
    left: 0;
    z-index: 50;
    min-width: 210px;
    padding: 6px;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--surface);
    box-shadow: var(--shadow-page);
  }

  .menu-item {
    display: flex;
    align-items: center;
    gap: 2px;
    width: 100%;
    height: 28px;
    padding: 0 8px;
    border-radius: 6px;
    font-size: 12px;
    text-align: left;
    color: var(--ink);
  }

  .menu-item:hover:not(:disabled) {
    background: var(--hover);
  }

  .menu-item:disabled {
    opacity: 0.4;
    cursor: default;
  }

  .menu-check {
    width: 16px;
    color: var(--brand);
  }

  .menu-label {
    flex: 1 1 auto;
  }

  .menu-key {
    color: var(--muted-2);
    font-size: 11px;
  }

  .menu-sep {
    height: 1px;
    margin: 5px 6px;
    background: var(--border);
  }
</style>
