<script lang="ts">
  import Icon from '../lib/Icon.svelte';
  import { strings } from '../lib/strings';
  import type { MoreAction } from '../lib/more-actions';

  interface Props {
    docName: string;
    /** 1-based current page number. */
    page: number;
    count: number;
    night: boolean;
    bookmarked: boolean;
    /** Null while the attachment list is still loading. */
    attachmentCount: number | null;
    onAction: (action: MoreAction) => void;
  }

  const { docName, page, count, night, bookmarked, attachmentCount, onAction }: Props =
    $props();
</script>

<div class="more">
  <div class="head">
    <h2 class="title">{strings.more}</h2>
    <p class="subtitle">{docName} · {strings.pageIndicator(page, count)}</p>
  </div>

  <section class="group">
    <h3 class="group-title">{strings.readingSection}</h3>
    <button class="row" onclick={() => onAction('present')}>
      <span class="row-left">
        <span class="row-icon"><Icon name="play" size={18} /></span>
        <span class="row-label">{strings.presentFromStart}</span>
      </span>
      <span class="row-right">
        <span class="chevron"><Icon name="chevron-right" size={16} /></span>
      </span>
    </button>
    <button
      class="row"
      role="switch"
      aria-checked={night}
      onclick={() => onAction('theme')}
    >
      <span class="row-left">
        <span class="row-icon"><Icon name="moon" size={18} /></span>
        <span class="row-label">{strings.nightMode}</span>
      </span>
      <span class="switch" class:on={night} aria-hidden="true"><span class="knob"></span></span>
    </button>
  </section>

  <section class="group">
    <h3 class="group-title">{strings.documentSection}</h3>
    <button class="row" onclick={() => onAction('bookmark')}>
      <span class="row-left">
        <span class="row-icon"><Icon name="bookmark" size={18} /></span>
        <span class="row-label">{bookmarked ? strings.removeBookmark : strings.addBookmark}</span>
      </span>
      <span class="row-right">
        <span class="value">{strings.pageLabel(page)}</span>
      </span>
    </button>

    <button class="row" onclick={() => onAction('attachments')}>
      <span class="row-left">
        <span class="row-icon"><Icon name="file" size={18} /></span>
        <span class="row-label">{strings.attachments}</span>
      </span>
      <span class="row-right">
        {#if attachmentCount !== null}
          <span class="value">{strings.items(attachmentCount)}</span>
        {/if}
        <span class="chevron"><Icon name="chevron-right" size={16} /></span>
      </span>
    </button>

    <button class="row" onclick={() => onAction('share')}>
      <span class="row-left">
        <span class="row-icon"><Icon name="share" size={18} /></span>
        <span class="row-label">{strings.share}</span>
      </span>
      <span class="row-right">
        <span class="chevron"><Icon name="chevron-right" size={16} /></span>
      </span>
    </button>

    <button class="row" onclick={() => onAction('export')}>
      <span class="row-left">
        <span class="row-icon"><Icon name="download" size={18} /></span>
        <span class="row-label">{strings.export}</span>
      </span>
      <span class="row-right">
        <span class="chevron"><Icon name="chevron-right" size={16} /></span>
      </span>
    </button>

    <button class="row" onclick={() => onAction('info')}>
      <span class="row-left">
        <span class="row-icon"><Icon name="info" size={18} /></span>
        <span class="row-label">{strings.fileInfo}</span>
      </span>
      <span class="row-right">
        <span class="chevron"><Icon name="chevron-right" size={16} /></span>
      </span>
    </button>
  </section>

  <section class="group">
    <h3 class="group-title">{strings.appSection}</h3>
    <button class="row" onclick={() => onAction('settings')}>
      <span class="row-left">
        <span class="row-icon"><Icon name="settings" size={18} /></span>
        <span class="row-label">{strings.settings}</span>
      </span>
      <span class="row-right">
        <span class="chevron"><Icon name="chevron-right" size={16} /></span>
      </span>
    </button>
  </section>
</div>

<style>
  .more {
    display: flex;
    flex: 1 1 auto;
    flex-direction: column;
    min-height: 0;
    padding: 0 0 26px;
    overflow-y: auto;
    -webkit-overflow-scrolling: touch;
  }

  .head {
    flex: none;
    padding: 0 20px 6px;
  }

  .title {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
    line-height: 1.4;
    color: var(--ink);
  }

  .subtitle {
    margin: 2px 0 0;
    overflow: hidden;
    font-size: 10.5px;
    line-height: 1.4;
    color: var(--muted-2);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .group {
    flex: none;
    padding: 0 20px;
  }

  .group-title {
    display: flex;
    align-items: center;
    height: 30px;
    margin: 0;
    padding-top: 8px;
    font-size: 11px;
    font-weight: 600;
    line-height: 1.4;
    color: var(--muted-2);
    box-sizing: border-box;
  }

  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    width: 100%;
    height: 48px;
    color: var(--ink);
    text-align: left;
  }

  .row + .row {
    border-top: 1px solid var(--hairline);
  }

  .row:active {
    background: var(--surface-2);
  }

  .row-left {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }

  .row-icon {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 24px;
    height: 24px;
    color: var(--muted);
  }

  .row-label {
    overflow: hidden;
    font-size: 13px;
    font-weight: 500;
    line-height: 1.4;
    color: var(--ink);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .row-right {
    display: inline-flex;
    flex: none;
    align-items: center;
    gap: 4px;
  }

  .value {
    font-size: 10.5px;
    line-height: 1.4;
    color: var(--muted-2);
  }

  .chevron {
    display: inline-flex;
    color: var(--chevron);
  }

  .switch {
    position: relative;
    display: inline-block;
    flex: none;
    width: 42px;
    height: 24px;
    border-radius: var(--r-pill);
    background: var(--border-2);
    transition: background-color 160ms ease;
  }

  .switch.on {
    background: var(--brand);
  }

  .knob {
    position: absolute;
    top: 2px;
    left: 2px;
    width: 20px;
    height: 20px;
    border-radius: 50%;
    background: #fff;
    box-shadow: 0 1px 2px rgba(11, 18, 32, 0.15);
    transition: transform 160ms ease;
  }

  .switch.on .knob {
    transform: translateX(18px);
  }
</style>
