<script lang="ts">
  import { app, reader, setShellPreference, setTheme } from '../lib/state.svelte';
  import { isTauri } from '../lib/engine-select';
  import { strings } from '../lib/strings';
  import { setTileMode, tileMode } from '../lib/tile-mode';
  import { version as appVersion } from '../../package.json';

  /** Settings are UI-only until the engine port exposes cache options. */
  let memory = $state<'low' | 'balanced' | 'fast'>('balanced');
</script>

<div class="body">

  <h3>瓷砖渲染</h3>
  <div class="seg">
    <button class:active={$tileMode === 'img'} onclick={() => setTileMode('img')}>图像</button>
    <button class:active={$tileMode === 'canvas'} onclick={() => setTileMode('canvas')}>画布</button>
  </div>
  <p class="note">图像模式交给系统图像管线解码；画布模式的位图由阅读器自己持有，换文档即释放。两者都不写磁盘缓存。</p>
  <h3>阅读模式</h3>
  <div class="seg">
    <button class:active={reader.continuous} onclick={() => (reader.continuous = true)}>连续滚动</button>
    <button class:active={!reader.continuous} onclick={() => (reader.continuous = false)}>单页</button>
  </div>
  <p class="note">连续滚动为默认；单页模式一屏一页，可用底部页码切换。</p>

  <h3>{strings.theme}</h3>
  <div class="seg">
    <button class:active={app.theme === 'light'} onclick={() => setTheme('light')}>
      {strings.themeLight}
    </button>
    <button class:active={app.theme === 'dark'} onclick={() => setTheme('dark')}>
      {strings.themeDark}
    </button>
  </div>

  {#if !isTauri()}
    <h3>{strings.interfaceMode}</h3>
    <div class="seg">
      <button class:active={app.shellPreference === 'auto'} onclick={() => setShellPreference('auto')}>
        {strings.interfaceAuto}
      </button>
      <button
        class:active={app.shellPreference === 'desktop'}
        onclick={() => setShellPreference('desktop')}
      >
        {strings.interfaceDesktop}
      </button>
      <button
        class:active={app.shellPreference === 'mobile'}
        onclick={() => setShellPreference('mobile')}
      >
        {strings.interfaceMobile}
      </button>
    </div>
    <p class="note">{strings.interfaceModeNote}</p>
  {/if}

  <h3>{strings.memory}</h3>
  <div class="seg">
    <button class:active={memory === 'low'} onclick={() => (memory = 'low')}>{strings.memoryLow}</button>
    <button class:active={memory === 'balanced'} onclick={() => (memory = 'balanced')}>
      {strings.memoryBalanced}
    </button>
    <button class:active={memory === 'fast'} onclick={() => (memory = 'fast')}>{strings.memoryFast}</button>
  </div>
  <p class="note">移动端默认 32 MB 页面缓存 / 96 MB 图像预算 / 32 MB 瓦片缓存。</p>

  <h3>{strings.engine}</h3>
  <p class="row">{strings.engineMock}</p>
  <p class="note">接入 wasm 端口后此处显示后端、缓存与解析耗时。</p>

  <h3>{strings.about}</h3>
  <p class="row">{strings.appName} · {appVersion}</p>
  <p class="note">版式文档阅读器，支持 OFD / PDF / DOCX / PPTX / Markdown。</p>
</div>

<style>
  .body {
    flex: 1 1 auto;
    overflow: auto;
    padding: 4px 20px calc(20px + var(--inset-bottom));
  }

  h3 {
    margin: 16px 0 8px;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.02em;
    text-transform: none;
    color: var(--muted-2);
  }

  .seg {
    display: flex;
    gap: 4px;
    padding: 4px;
    border-radius: var(--r-card);
    background: var(--surface-2);
  }

  .seg button {
    flex: 1 1 0;
    height: 30px;
    border-radius: 8px;
    font-size: 12px;
    color: var(--muted);
  }

  .seg button.active {
    background: var(--bg);
    color: var(--ink);
    font-weight: 600;
    box-shadow: 0 1px 2px rgba(11, 18, 32, 0.08);
  }

  .row {
    margin: 0;
    padding: 12px 0;
    font-size: 12.5px;
    color: var(--ink);
    border-bottom: 1px solid var(--hairline);
  }

  .note {
    margin: 8px 0 0;
    font-size: 10.5px;
    line-height: 1.5;
    color: var(--muted-2);
  }
</style>
