<script lang="ts">
  import { strings } from '../lib/strings';
  import type { DocInfo } from '../lib/port';
  import type { PageSize } from '../lib/geometry';

  interface Props {
    doc: DocInfo;
  }

  const { doc }: Props = $props();

  function formatOf(name: string): string {
    const dot = name.lastIndexOf('.');
    return dot >= 0 && dot < name.length - 1 ? name.slice(dot + 1).toUpperCase() : '—';
  }

  function pageSize(size: PageSize | undefined): string {
    if (!size) return '—';
    const [width, height] = size;
    const label =
      Math.abs(width - 210) < 2 && Math.abs(height - 297) < 2
        ? 'A4'
        : Math.abs(width - 297) < 2 && Math.abs(height - 420) < 2
          ? 'A3'
          : '';
    const dims = `${Math.round(width)} × ${Math.round(height)} mm`;
    return label ? `${label} · ${dims}` : dims;
  }
</script>

<div class="info">
  <h2 class="title">{strings.fileInfo}</h2>
  <dl class="rows">
    <div class="row">
      <dt>{strings.fileName}</dt>
      <dd title={doc.name}>{doc.name}</dd>
    </div>
    <div class="row">
      <dt>{strings.format}</dt>
      <dd>{formatOf(doc.name)}</dd>
    </div>
    <div class="row">
      <dt>{strings.pageCount}</dt>
      <dd>{strings.pages(doc.pageCount)}</dd>
    </div>
    <div class="row">
      <dt>{strings.pageSize}</dt>
      <dd>{pageSize(doc.pageSizesMm[0])}</dd>
    </div>
    <div class="row">
      <dt>{strings.encrypted}</dt>
      <dd>{doc.encrypted ? strings.yes : strings.no}</dd>
    </div>
    {#if doc.path}
      <div class="row">
        <dt>{strings.sourcePath}</dt>
        <dd class="path" title={doc.path}>{doc.path}</dd>
      </div>
    {/if}
  </dl>
</div>

<style>
  .info {
    display: flex;
    flex: 1 1 auto;
    flex-direction: column;
    min-height: 0;
    padding: 0 20px 26px;
    overflow-y: auto;
    -webkit-overflow-scrolling: touch;
  }

  .title {
    flex: none;
    margin: 0 0 4px;
    font-size: 15px;
    font-weight: 600;
    line-height: 1.4;
    color: var(--ink);
  }

  .rows {
    display: flex;
    flex-direction: column;
    margin: 0;
  }

  .row {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 16px;
    padding: 12px 0;
    border-bottom: 1px solid var(--hairline);
  }

  .row:last-child {
    border-bottom: 0;
  }

  dt {
    flex: none;
    font-size: 12px;
    color: var(--muted);
  }

  dd {
    min-width: 0;
    margin: 0;
    overflow: hidden;
    font-size: 12px;
    line-height: 1.5;
    color: var(--ink);
    text-align: right;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  dd.path {
    white-space: normal;
    overflow-wrap: anywhere;
  }
</style>
