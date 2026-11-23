/**
 * UI diagnostics.
 *
 * The Tauri WebView has no console I can attach to from a headless probe, so important UI
 * events are forwarded to the shell's stderr through the `frontend_log` command. Outside the
 * shell they go to the browser console.
 */
import { isTauri } from './engine-select';

type Invoke = (command: string, args: Record<string, unknown>) => Promise<unknown>;

let invoke: Invoke | null = null;

if (isTauri()) {
  void import('@tauri-apps/api/core').then((module) => {
    invoke = module.invoke as Invoke;
  });
}

export function uiLog(message: string): void {
  if (invoke) {
    void invoke('frontend_log', { message }).catch(() => {
      /* diagnostics must never break the UI */
    });
    return;
  }
  console.debug(`[ui] ${message}`);
}
