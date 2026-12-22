<script lang="ts">
  import Icon from '../lib/Icon.svelte';
  import { reader } from '../lib/state.svelte';
  import { strings } from '../lib/strings';
  import type { ReaderPort, SearchHit } from '../lib/port';
  import { uiLog } from '../lib/ui-log';

  interface Props {
    port: ReaderPort;
    onPick: (page: number) => void;
    onBack: () => void;
  }

  const { port, onPick, onBack }: Props = $props();

  let input = $state<HTMLInputElement | null>(null);
  let timer: number | undefined;

  const hits = $derived(reader.hits);
  const total = $derived(hits.reduce((sum, hit) => sum + hit.count, 0));
  const pages = $derived(new Set(hits.map((hit) => hit.page)).size);

  $effect(() => {
    input?.focus();
  });

  async function search(query: string): Promise<void> {
    reader.query = query;
    if (!query.trim()) {
      reader.hits = [];
      return;
    }
    reader.searching = true;
    // A new query must stop the previous scan: the engine thread would otherwise keep parsing
    // the old document for tens of seconds and delay both results and page rendering.
    void port.cancelSearch?.();
    // A streaming search lists each matching page as soon as it has been scanned; a full scan
    // of a 1600-page document takes tens of seconds, so waiting for it is unusable.
    const stream = port.searchStream?.bind(port);
    if (stream) {
      reader.hits = [];
      let pending: SearchHit[] = [];
      let frame = 0;
      const flush = () => {
        frame = 0;
        if (pending.length === 0) return;
        reader.hits = [...reader.hits, ...pending];
        pending = [];
      };
      try {
        await stream(query, (batch) => {
          if (reader.query !== query) return;
          pending.push(...batch);
          if (!frame) {
            frame = requestAnimationFrame(flush);
          }
        });
        flush();
      } catch (error) {
        uiLog("search stream failed: ${String(error)}");
      } finally {
        reader.searching = false;
      }
      return;
    }
    try {
      reader.hits = await port.search(query);
    } catch {
      reader.hits = [];
    } finally {
      reader.searching = false;
    }
  }

  function onInput(event: Event): void {
    const query = (event.currentTarget as HTMLInputElement).value;
    reader.query = query;
    window.clearTimeout(timer);
    timer = window.setTimeout(() => void search(query), 220);
  }
</script>

<div class="panel-root">
<header class="head">
  <button class="icon-btn" onclick={onBack} aria-label={strings.back}>
    <Icon name="chevron-left" />
  </button>
  <label class="input">
    <Icon name="search" size={15} />
    <input
      bind:this={input}
      value={reader.query}
      oninput={onInput}
      placeholder={strings.searchPlaceholder}
      enterkeyhint="search"
      autocomplete="off"
      spellcheck="false"
    />
    {#if reader.query}
      <button class="clear" onclick={() => void search('')} aria-label={strings.clear}>
        <Icon name="x" size={14} />
      </button>
    {/if}
  </label>
</header>

<div class="meta">
  <span>{reader.searching ? strings.searching : strings.matches(total, pages)}</span>
  <span class="sort">{strings.sortByPage}</span>
</div>

<div class="results">
  {#if hits.length === 0}
    <p class="empty">{reader.query ? strings.noMatches : strings.searchEmpty}</p>
  {:else}
    {#each hits as hit, index (hit.page + '-' + index)}
      <button class="hit" class:first={index === 0} onclick={() => {
            void port.cancelSearch?.();
            onPick(hit.page);
          }}>
        <span class="hit-top">
          <span class="chip">{strings.pageLabel(hit.page + 1)}</span>
          <span class="count">{strings.hitCount(hit.count)}</span>
        </span>
        <span class="snippet">{hit.snippet}</span>
      </button>
    {/each}
  {/if}
</div>
</div>

<style>
  .panel-root {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: none;
    height: calc(56px + var(--inset-top));
    padding: var(--inset-top) 12px 0;
  }

  .input {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: 1 1 auto;
    height: 38px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--r-card);
    background: var(--surface-2);
    color: var(--ink-strong);
  }

  .input input {
    flex: 1 1 auto;
    min-width: 0;
    border: 0;
    outline: none;
    background: transparent;
    font: inherit;
    font-size: 12.5px;
    color: var(--ink);
  }

  .input input::placeholder {
    color: var(--muted-2);
  }

  .clear {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 18px;
    height: 18px;
    border-radius: 50%;
    color: var(--muted);
    background: var(--border);
  }

  .meta {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex: none;
    height: 26px;
    padding: 0 16px;
    font-size: 10.5px;
    color: var(--muted-2);
  }

  .sort {
    color: var(--brand);
  }

  .results {
    flex: 1 1 auto;
    display: flex;
    flex-direction: column;
    gap: 8px;
    overflow: auto;
    padding: 4px 12px calc(12px + var(--inset-bottom));
    -webkit-overflow-scrolling: touch;
  }

  .hit {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 12px;
    text-align: left;
    border: 1px solid var(--hairline);
    border-radius: var(--r-card);
    background: var(--bg);
  }

  .hit.first {
    border-color: var(--brand-border);
    background: var(--brand-soft);
  }

  .hit-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .chip {
    display: inline-flex;
    align-items: center;
    height: 20px;
    padding: 0 7px;
    border-radius: 5px;
    background: var(--brand-soft-2);
    font-size: 10px;
    color: var(--ink-strong);
  }

  .count {
    font-family: 'Inter', var(--font-ui);
    font-size: 9.5px;
    color: var(--muted-2);
  }

  .snippet {
    font-size: 11.5px;
    line-height: 1.6;
    color: var(--muted);
  }

  .hit.first .snippet {
    color: var(--ink);
  }

  .empty {
    margin: 60px 0;
    font-size: 12px;
    color: var(--muted-2);
    text-align: center;
  }
</style>
