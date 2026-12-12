/**
 * Copying text that the reader drew itself.
 *
 * The async Clipboard API only exists in a secure context, which an http page (the LAN
 * deployment) and some WebViews are not: there `navigator.clipboard` is missing or the call
 * rejects, so the copy button of the selection toolbar did nothing. Fall back to the
 * `execCommand("copy")` route, which those contexts do support.
 */

/** Copies `text`; resolves to whether the browser accepted it. */
export async function copyText(text: string): Promise<boolean> {
  if (!text) return false;
  if (window.isSecureContext && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      // Permission denied or a document without focus: try the legacy route below.
    }
  }
  return copyWithSelection(text);
}

/**
 * Copies through a temporary textarea.
 *
 * The textarea has to be in the document and selected for `execCommand` to see it. It is
 * off-screen and readonly so the page does not scroll or open a keyboard on a phone.
 */
function copyWithSelection(text: string): boolean {
  const area = document.createElement('textarea');
  area.value = text;
  area.readOnly = true;
  area.setAttribute('aria-hidden', 'true');
  area.style.position = 'fixed';
  area.style.top = '-1000px';
  area.style.left = '-1000px';
  area.style.opacity = '0';
  document.body.appendChild(area);
  const previous = document.activeElement as HTMLElement | null;
  let copied = false;
  try {
    area.select();
    area.setSelectionRange(0, text.length);
    copied = document.execCommand('copy');
  } catch {
    copied = false;
  } finally {
    area.remove();
    previous?.focus?.();
  }
  return copied;
}
