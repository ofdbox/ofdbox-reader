<script lang="ts">
  import Icon from '../lib/Icon.svelte';
  import Sheet from './Sheet.svelte';
  import { strings } from '../lib/strings';

  interface Props {
    open: boolean;
    wrong: boolean;
    busy: boolean;
    onSubmit: (password: string) => void;
    onCancel: () => void;
  }

  const { open, wrong, busy, onSubmit, onCancel }: Props = $props();

  let password = $state('');
  let input = $state<HTMLInputElement | null>(null);

  $effect(() => {
    if (open) {
      password = '';
      queueMicrotask(() => input?.focus());
    }
  });

  function submit(event: Event) {
    event.preventDefault();
    if (password) onSubmit(password);
  }
</script>

<Sheet {open} onClose={onCancel}>
  <form class="body" onsubmit={submit}>
    <span class="lock"><Icon name="file" size={22} /></span>
    <h2>{strings.passwordTitle}</h2>
    <p class="hint">{strings.passwordHint}</p>

    <input
      bind:this={input}
      bind:value={password}
      class="input"
      class:wrong
      type="password"
      autocomplete="current-password"
      placeholder={strings.passwordTitle}
      enterkeyhint="go"
    />
    {#if wrong}
      <p class="error">{strings.passwordWrong}</p>
    {/if}

    <div class="actions">
      <button type="button" class="ghost" onclick={onCancel}>{strings.passwordCancel}</button>
      <button type="submit" class="primary" disabled={busy || !password}>
        {busy ? strings.opening : strings.passwordConfirm}
      </button>
    </div>
  </form>
</Sheet>

<style>
  .body {
    display: flex;
    flex-direction: column;
    align-items: stretch;
    gap: 8px;
    padding: 4px 20px calc(20px + var(--inset-bottom));
  }

  .lock {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    align-self: center;
    width: 48px;
    height: 48px;
    border-radius: 14px;
    background: var(--brand-soft);
    color: var(--brand);
  }

  h2 {
    margin: 4px 0 0;
    font-size: 15px;
    font-weight: 600;
    text-align: center;
    color: var(--ink);
  }

  .hint {
    margin: 0;
    font-size: 11px;
    line-height: 1.5;
    text-align: center;
    color: var(--muted-2);
  }

  .input {
    height: 42px;
    margin-top: 10px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--r-card);
    background: var(--surface-2);
    color: var(--ink);
    font: inherit;
    font-size: 13px;
    outline: none;
  }

  .input:focus {
    border-color: var(--brand-border);
    background: var(--bg);
  }

  .input.wrong {
    border-color: #d05a4a;
  }

  .error {
    margin: 0;
    font-size: 10.5px;
    color: #d05a4a;
  }

  .actions {
    display: flex;
    gap: 8px;
    margin-top: 14px;
  }

  .actions button {
    flex: 1 1 0;
    height: 42px;
    border-radius: var(--r-btn);
    font-size: 13px;
    font-weight: 600;
  }

  .ghost {
    background: var(--surface-2);
    color: var(--muted);
  }

  .primary {
    background: var(--brand);
    color: #fff;
  }

  .primary:disabled {
    opacity: 0.6;
  }
</style>
